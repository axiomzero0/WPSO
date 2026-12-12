//! The e-graph engine: hash-consed equivalence classes over the pure
//! value domain of one basic block.
//!
//! # How It Works
//!
//! An e-node is a symbol plus child e-class references:
//!
//! * [`Symbol::Const`] holds an integer or bool constant with its type
//!   kind and bits.
//! * [`Symbol::Op`] holds a pure opcode, its projection (the wrapped
//!   result or the trap flag of a checked operation), its type kind,
//!   and the operand classes.
//! * [`Symbol::Leaf`] holds a block input value id (parameters, values
//!   defined in other blocks, and the results of pinned instructions
//!   such as loads and calls), which join the graph as opaque leaves.
//!
//! E-classes are union-find sets of e-nodes. The node table maps a
//! canonicalized node key (symbol plus `find`-resolved children) to
//! its node id; congruence closure emerges because two nodes with
//! equal keys are one node. [`EGraph::rebuild`] re-canonicalizes
//! every node's children after unions and merges classes that become
//! congruent, restoring the hash-consing invariant. The constant
//! analysis records, per class, the constant every member computes
//! when all members are decided, which the saturator uses to fold
//! constants.
//!
//! # Why It Works
//!
//! Unions come only from verified rule applications and congruence
//! merging; both preserve the invariant that all members of a class
//! compute the same value from equal inputs. The storage is
//! preallocated at construction: node and class slabs are bounded
//! arenas, and the node table's key and id vectors are reserved to
//! capacity, so no operation on a live e-graph allocates. Capacity
//! exhaustion is an explicit [`CapacityError`] outcome (WPSO design
//! section 13.9).
//!
//! # Determinism
//!
//! All iteration is over dense node and class ids in insertion order,
//! and unions root the class with the smaller id, so two identical
//! saturation runs produce identical e-graphs.
//!
//! # Memory Management
//!
//! `EGraph::with_capacity` reserves every slab and table once; push
//! and union paths perform no allocation. The struct owns all
//! storage; dropping it frees the slabs.
//!
//! # Errors
//!
//! [`CapacityError`] reports which bound the graph reached. No
//! operation panics on user-controlled input size.
//!
//! # Testing
//!
//! Unit tests cover hash-consing, union-find, rebuild congruence
//! merging, constant analysis, and capacity exhaustion. The
//! saturation tests in this crate drive the engine end to end.

use wpso_core::semantics::{EvalOutcome, bit_width, eval, mask};
use wpso_core::{BoundedArena, CapacityError};
use wpso_tir::model::{Opcode, TypeKind, ValueId};

/// An e-class reference.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct ClassId(pub u32);

/// An e-node reference.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(pub u32);

/// The symbol of an e-node.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Symbol {
    /// An integer constant of the given kind and bits.
    Const { kind: TypeKind, bits: u64 },
    /// A bool constant.
    ConstBool(bool),
    /// A pure operation: opcode, projection, and the operand kind,
    /// which fixes the width and signedness of the computation.
    Op {
        opcode: Opcode,
        flag: bool,
        kind: TypeKind,
    },
    /// A block input or pinned-instruction result, opaque to rewrite
    /// rules but a full participant in congruence.
    Leaf(ValueId),
}

/// One e-node: symbol, canonical child classes at rebuild time, and
/// the class it currently belongs to.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    symbol: Symbol,
    children: [ClassId; 3],
    arity: u8,
    class: ClassId,
}

impl Node {
    /// The node's symbol.
    #[must_use]
    pub const fn symbol(&self) -> &Symbol {
        &self.symbol
    }

    /// The node's child classes, canonical after rebuild.
    #[must_use]
    pub fn children(&self) -> &[ClassId] {
        &self.children[..usize::from(self.arity)]
    }

    /// The node's owning class (canonical after rebuild).
    #[must_use]
    pub const fn class(&self) -> ClassId {
        self.class
    }
}

/// An e-class: union-find parent pointer and the head of its node
/// list. The node list is intrusive: each node knows its class, and
/// iteration walks node ids in insertion order, filtering by owner,
/// which keeps iteration deterministic without per-class vectors.
#[derive(Clone, Copy, Debug)]
struct Class {
    parent: ClassId,
}

/// The per-class constant analysis: `None` until decided, then the
/// bits every member computes, or `Contradiction` when members
/// disagree (which a sound rule set never produces; the gate reports
/// it if it ever appears).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ConstValue {
    /// The class computes this constant.
    Known(u64),
    /// Members computed different constants; a rule defect.
    Contradiction,
}

/// An e-graph over the pure value domain of one block.
pub struct EGraph {
    nodes: BoundedArena<Node>,
    classes: BoundedArena<Class>,
    /// Union-find rank for deterministic union by smaller id.
    /// Sorted keys over a reserved vector: binary-search lookup,
    /// memmove insert, no allocation after construction.
    table_keys: Vec<SymbolKey>,
    table_values: Vec<NodeId>,
    constant: Vec<Option<ConstValue>>,
    capacity: usize,
}

/// A hashable-by-order key for the node table: the symbol plus up to
/// three child classes. `PartialEq` and `Ord` are derived, so table
/// iteration and lookups are deterministic.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct SymbolKey {
    symbol: SymbolKeyTag,
    kind: TypeKind,
    bits: u64,
    opcode: u16,
    flag: bool,
    leaf: ValueId,
    children: [ClassId; 3],
    arity: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum SymbolKeyTag {
    Const,
    ConstBool,
    Op,
    Leaf,
}

impl EGraph {
    /// Creates an empty e-graph with capacity for `nodes` nodes and
    /// matching classes and table slots.
    ///
    /// The one-time reservations happen here, outside the hot path.
    #[must_use]
    pub fn with_capacity(nodes: usize) -> Self {
        Self {
            nodes: BoundedArena::new(nodes, placeholder_node()),
            classes: BoundedArena::new(nodes, Class { parent: ClassId(0) }),
            table_keys: Vec::with_capacity(nodes),
            table_values: Vec::with_capacity(nodes),
            constant: vec![None; nodes],
            capacity: nodes,
        }
    }

    /// The node capacity.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// The number of live nodes.
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The number of classes created.
    #[must_use]
    pub fn class_count(&self) -> usize {
        self.classes.len()
    }

    /// Creates a fresh, empty class.
    ///
    /// # Errors
    ///
    /// Returns [`CapacityError`] when the class slab is exhausted.
    pub fn new_class(&mut self) -> Result<ClassId, CapacityError> {
        // Class ids are slab indices into the u32 id space; a length
        // beyond it means the class slab outgrew its id capacity.
        let index = u32::try_from(self.classes.len()).map_err(|_| CapacityError {
            capacity: self.classes.capacity(),
        })?;
        let id = ClassId(index);
        self.classes.push(Class { parent: id })?;
        Ok(id)
    }

    /// The canonical representative of a class, read-only: walks the
    /// parent chain without path compression. Match helpers that hold
    /// shared borrows use this; mutation paths use `find`.
    #[must_use]
    pub fn canonical(&self, class: ClassId) -> ClassId {
        let mut current = class;
        loop {
            let parent = self.classes.get(current.0 as usize).parent;
            if parent == current {
                return current;
            }
            current = parent;
        }
    }

    /// Union-find find with path halving.
    #[must_use]
    pub fn find(&mut self, class: ClassId) -> ClassId {
        let mut current = class;
        loop {
            let parent = self.classes.get(current.0 as usize).parent;
            if parent == current {
                return current;
            }
            let grandparent = self.classes.get(parent.0 as usize).parent;
            self.classes.set(
                current.0 as usize,
                Class {
                    parent: grandparent,
                },
            );
            current = grandparent;
        }
    }

    /// Unions two classes. The smaller id becomes the root, which
    /// keeps canonicalization deterministic.
    ///
    /// # Errors
    ///
    /// Returns [`CapacityError`] never for union itself; the result
    /// type exists to keep the saturation loop's error plumbing
    /// uniform.
    pub fn union(&mut self, a: ClassId, b: ClassId) -> Result<ClassId, CapacityError> {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return Ok(ra);
        }
        let (root, absorbed) = if ra.0 < rb.0 { (ra, rb) } else { (rb, ra) };
        self.classes
            .set(absorbed.0 as usize, Class { parent: root });
        // Merge constant analyses.
        let left = self.constant[absorbed.0 as usize];
        let right = self.constant[root.0 as usize];
        let merged = match (left, right) {
            (None, other) | (other, None) => other,
            (Some(ConstValue::Known(a)), Some(ConstValue::Known(b))) => {
                if a == b {
                    Some(ConstValue::Known(a))
                } else {
                    Some(ConstValue::Contradiction)
                }
            }
            (Some(ConstValue::Contradiction), _) | (_, Some(ConstValue::Contradiction)) => {
                Some(ConstValue::Contradiction)
            }
        };
        self.constant[root.0 as usize] = merged;
        Ok(root)
    }

    /// Adds a node; when its key already exists, returns the existing
    /// node and class unchanged. Fresh nodes create their class.
    ///
    /// # Errors
    ///
    /// Returns [`CapacityError`] when a slab is exhausted; nothing is
    /// written then.
    ///
    /// # Panics
    ///
    /// Panics when the operand count does not fit `u8`; the
    /// three-operand bound checked first guarantees this cannot
    /// happen.
    pub fn add_node(
        &mut self,
        symbol: Symbol,
        children: &[ClassId],
    ) -> Result<(NodeId, ClassId), CapacityError> {
        if children.len() > 3 {
            // Symbols in this graph have at most three operands.
            return Err(CapacityError { capacity: 0 });
        }
        // The guard above bounds the arity to three.
        let arity = u8::try_from(children.len()).expect("at most three operands, checked above");
        let mut key_children = [ClassId(0); 3];
        for (index, child) in children.iter().enumerate() {
            key_children[index] = self.find(*child);
        }
        let key = key_of(&symbol, &key_children, arity);
        if let Some(existing) = self.lookup_key(&key) {
            let node = self.nodes.get(existing.0 as usize);
            return Ok((existing, node.class()));
        }
        // One node needs one node slot and at most one class slot; the
        // class count never exceeds the node count, so checking the
        // node slab covers both and keeps the invariant that class ids
        // index the constant vector.
        if self.nodes.free() == 0 {
            return Err(CapacityError {
                capacity: self.capacity,
            });
        }
        let class = self.new_class()?;
        let node = Node {
            symbol,
            children: key_children,
            arity,
            class,
        };
        let node_id = NodeId(u32::try_from(self.nodes.len()).map_err(|_| CapacityError {
            capacity: self.capacity,
        })?);
        self.nodes.push(node)?;
        self.table_insert(key, node_id);
        // Seed the constant analysis for constant symbols.
        let const_value = match symbol {
            Symbol::Const { bits, .. } => Some(ConstValue::Known(bits)),
            Symbol::ConstBool(value) => Some(ConstValue::Known(u64::from(value))),
            _ => None,
        };
        self.constant[class.0 as usize] = const_value;
        Ok((node_id, class))
    }

    /// Looks a node up by symbol and children without adding it.
    #[must_use]
    pub fn lookup(&mut self, symbol: &Symbol, children: &[ClassId]) -> Option<(NodeId, ClassId)> {
        let mut key_children = [ClassId(0); 3];
        if children.len() > key_children.len() {
            return None;
        }
        for (index, child) in children.iter().enumerate() {
            key_children[index] = self.find(*child);
        }
        let key = key_of(symbol, &key_children, u8::try_from(children.len()).ok()?);
        self.lookup_key(&key)
            .map(|node_id| (node_id, self.nodes.get(node_id.0 as usize).class()))
    }

    /// The constant analysis of a class, if decided.
    #[must_use]
    pub fn class_constant(&self, class: ClassId) -> Option<ConstValue> {
        self.constant[class.0 as usize]
    }

    /// Updates a class's constant analysis to a known value, merging
    /// with any existing knowledge.
    pub fn note_constant(&mut self, class: ClassId, value: u64) {
        let slot = &mut self.constant[class.0 as usize];
        *slot = match (*slot, Some(ConstValue::Known(value))) {
            (None, other) => other,
            (Some(ConstValue::Known(a)), Some(ConstValue::Known(b))) if a == b => {
                Some(ConstValue::Known(a))
            }
            _ => Some(ConstValue::Contradiction),
        };
    }

    /// Rebuilds the congruence-closure invariants: canonicalizes every
    /// node's children with `find`, re-keys the table, and unions
    /// classes whose nodes became congruent. Returns how many merge
    /// rounds it ran; a full rebuild repeats until a fixpoint or the
    /// round bound, and reports whether it reached the fixpoint.
    ///
    /// # Errors
    ///
    /// Returns [`CapacityError`] when the table or slabs are
    /// exhausted mid-rebuild; the graph stays usable with the last
    /// consistent keying.
    pub fn rebuild(&mut self, max_rounds: usize) -> Result<bool, CapacityError> {
        let mut rounds = 0;
        loop {
            let merged = self.rebuild_once()?;
            rounds += 1;
            if !merged {
                return Ok(true);
            }
            if rounds >= max_rounds {
                return Ok(false);
            }
        }
    }

    fn rebuild_once(&mut self) -> Result<bool, CapacityError> {
        let mut merged = false;
        // Re-canonicalize every node's children in id order, then
        // re-key the table from scratch.
        self.table_keys.clear();
        self.table_values.clear();
        for index in 0..self.nodes.len() {
            let mut node = *self.nodes.get(index);
            for child in node.children.iter_mut().take(usize::from(node.arity)) {
                *child = self.find(*child);
            }
            node.class = self.find(node.class);
            self.nodes.set(index, node);
        }
        for index in 0..self.nodes.len() {
            let node = *self.nodes.get(index);
            let key = key_of(&node.symbol, &node.children, node.arity);
            if let Some(existing) = self.lookup_key(&key)
                && existing.0 as usize != index
            {
                let existing_class = self.nodes.get(existing.0 as usize).class();
                let _ = self.union(existing_class, node.class)?;
                merged = true;
            }
            self.table_insert(
                key,
                NodeId(u32::try_from(index).expect("add_node assigns u32 node ids")),
            );
        }
        Ok(merged)
    }

    /// Visits every node in insertion order.
    ///
    /// # Panics
    ///
    /// Panics when a node index does not fit the u32 id space; the
    /// graph's own push sequence guarantees this cannot happen.
    pub fn for_each_node(&self, mut visit: impl FnMut(NodeId, &Node)) {
        for index in 0..self.nodes.len() {
            visit(
                NodeId(u32::try_from(index).expect("add_node assigns u32 node ids")),
                self.nodes.get(index),
            );
        }
    }

    /// Reads one node by id. `Node` is `Copy`, so callers can iterate
    /// by index while mutating the graph.
    ///
    /// # Panics
    ///
    /// Panics when `index` is out of range; node ids come from the
    /// graph's own sequence.
    #[must_use]
    pub fn node(&self, index: usize) -> Node {
        *self.nodes.get(index)
    }

    /// Evaluates a node whose children are all constant classes.
    /// Returns the outcome when the node's semantics are total on the
    /// children's constants.
    #[must_use]
    pub fn eval_node(&self, node: &Node) -> Option<EvalOutcome> {
        let Symbol::Op { opcode, flag, kind } = node.symbol else {
            return None;
        };
        let mut bits = [0u64; 2];
        for (index, child) in node.children().iter().enumerate() {
            match self.class_constant(*child) {
                Some(ConstValue::Known(value)) => bits[index] = value,
                _ => return None,
            }
        }
        let outcome = eval(opcode, kind, bits[0], bits[1])?;
        if flag {
            // A flag projection's value is the flag itself, as a bool
            // bit pattern.
            let flag_value = outcome.flag?;
            Some(EvalOutcome {
                result: u64::from(flag_value),
                flag: Some(flag_value),
            })
        } else {
            Some(outcome)
        }
    }

    fn lookup_key(&self, key: &SymbolKey) -> Option<NodeId> {
        self.table_keys
            .binary_search_by(|probe| probe.cmp(key))
            .ok()
            .map(|index| self.table_values[index])
    }

    fn table_insert(&mut self, key: SymbolKey, node: NodeId) {
        let position = self
            .table_keys
            .binary_search_by(|probe| probe.cmp(&key))
            .unwrap_or_else(|position| position);
        self.table_keys.insert(position, key);
        self.table_values.insert(position, node);
    }

    /// The masked constant bits for a kind, used by pattern matching.
    #[must_use]
    pub fn kind_mask(kind: TypeKind) -> u64 {
        mask(bit_width(kind))
    }
}

fn placeholder_node() -> Node {
    Node {
        symbol: Symbol::Leaf(ValueId(0)),
        children: [ClassId(0); 3],
        arity: 0,
        class: ClassId(0),
    }
}

fn key_of(symbol: &Symbol, children: &[ClassId; 3], arity: u8) -> SymbolKey {
    let (tag, kind, bits, opcode, flag, leaf) = match *symbol {
        Symbol::Const { kind, bits } => (SymbolKeyTag::Const, kind, bits, 0, false, ValueId(0)),
        Symbol::ConstBool(value) => (
            SymbolKeyTag::ConstBool,
            TypeKind::Bool,
            u64::from(value),
            0,
            false,
            ValueId(0),
        ),
        Symbol::Op { opcode, flag, kind } => (
            SymbolKeyTag::Op,
            kind,
            0,
            opcode_index(opcode),
            flag,
            ValueId(0),
        ),
        Symbol::Leaf(value) => (SymbolKeyTag::Leaf, TypeKind::Unit, 0, 0, false, value),
    };
    SymbolKey {
        symbol: tag,
        kind,
        bits,
        opcode,
        flag,
        leaf,
        children: *children,
        arity,
    }
}

/// The stable ordinal of an opcode for table ordering.
fn opcode_index(opcode: Opcode) -> u16 {
    let keywords = [
        ("const_int", Opcode::ConstInt),
        ("const_float", Opcode::ConstFloat),
        ("const_bool", Opcode::ConstBool),
        ("const_char", Opcode::ConstChar),
        ("load", Opcode::Load),
        ("store", Opcode::Store),
        ("alloca", Opcode::AllocaStack),
        ("alloca_static", Opcode::AllocaStatic),
        ("add", Opcode::Add),
        ("sub", Opcode::Sub),
        ("mul", Opcode::Mul),
        ("div", Opcode::Div),
        ("rem", Opcode::Rem),
        ("checked_add", Opcode::CheckedAdd),
        ("checked_sub", Opcode::CheckedSub),
        ("checked_mul", Opcode::CheckedMul),
        ("checked_div", Opcode::CheckedDiv),
        ("checked_rem", Opcode::CheckedRem),
        ("checked_shl", Opcode::CheckedShl),
        ("checked_shr", Opcode::CheckedShr),
        ("wrapping_add", Opcode::WrappingAdd),
        ("wrapping_sub", Opcode::WrappingSub),
        ("wrapping_mul", Opcode::WrappingMul),
        ("wrapping_shl", Opcode::WrappingShl),
        ("wrapping_shr", Opcode::WrappingShr),
        ("bit_and", Opcode::BitAnd),
        ("bit_or", Opcode::BitOr),
        ("bit_xor", Opcode::BitXor),
        ("shift_left", Opcode::ShiftLeft),
        ("shift_right", Opcode::ShiftRight),
        ("cmp_eq", Opcode::CmpEq),
        ("cmp_ne", Opcode::CmpNe),
        ("cmp_lt", Opcode::CmpLt),
        ("cmp_le", Opcode::CmpLe),
        ("cmp_gt", Opcode::CmpGt),
        ("cmp_ge", Opcode::CmpGe),
        ("logical_and", Opcode::LogicalAnd),
        ("logical_or", Opcode::LogicalOr),
        ("logical_not", Opcode::LogicalNot),
        ("bit_not", Opcode::BitNot),
        ("neg", Opcode::Neg),
        ("select", Opcode::Select),
        ("branch", Opcode::Branch),
        ("cond_branch", Opcode::CondBranch),
        ("unreachable", Opcode::Unreachable),
        ("call_direct", Opcode::CallDirect),
        ("call_indirect", Opcode::CallIndirect),
        ("call_extern", Opcode::CallExtern),
        ("ret", Opcode::Ret),
        ("cast_bitcast", Opcode::CastBitcast),
        ("cast_trunc", Opcode::CastTrunc),
        ("cast_extend", Opcode::CastExtend),
        ("cast_inttoptr", Opcode::CastIntToPtr),
        ("cast_ptrtoint", Opcode::CastPtrToInt),
        ("atomic_load", Opcode::AtomicLoad),
        ("atomic_store", Opcode::AtomicStore),
        ("atomic_rmw", Opcode::AtomicRmw),
        ("fence", Opcode::Fence),
        ("volatile_load", Opcode::VolatileLoad),
        ("volatile_store", Opcode::VolatileStore),
        ("drop_owned", Opcode::DropOwned),
        ("copy_value", Opcode::CopyValue),
        ("move_value", Opcode::MoveValue),
    ];
    for (index, (_, candidate)) in keywords.iter().enumerate() {
        if *candidate == opcode {
            return u16::try_from(index).expect("bounded by the keyword table");
        }
    }
    u16::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    fn const_node(graph: &mut EGraph, bits: u64) -> ClassId {
        graph
            .add_node(
                Symbol::Const {
                    kind: TypeKind::U8,
                    bits,
                },
                &[],
            )
            .expect("capacity")
            .1
    }

    #[test]
    fn hash_consing_dedups_identical_nodes() {
        let mut graph = EGraph::with_capacity(16);
        let a = const_node(&mut graph, 1);
        let b = const_node(&mut graph, 1);
        assert_eq!(a, b, "identical constants share a class");
        let c = const_node(&mut graph, 2);
        assert_ne!(a, c);
        assert_eq!(graph.node_count(), 2);
    }

    #[test]
    fn congruent_nodes_merge_on_rebuild() {
        // (a + b) and (b + a) are distinct nodes until a union makes
        // the operands' classes equal; rebuild then merges them.
        let mut graph = EGraph::with_capacity(16);
        let a = const_node(&mut graph, 3);
        let b = const_node(&mut graph, 4);
        let plus = |graph: &mut EGraph, x: ClassId, y: ClassId| {
            graph
                .add_node(
                    Symbol::Op {
                        opcode: Opcode::WrappingAdd,
                        flag: false,
                        kind: TypeKind::U8,
                    },
                    &[x, y],
                )
                .expect("capacity")
                .1
        };
        let left = plus(&mut graph, a, b);
        let right = plus(&mut graph, b, a);
        assert_ne!(left, right, "distinct operand orders start distinct");
        graph.union(a, b).expect("union");
        graph.rebuild(8).expect("rebuild");
        assert_eq!(
            graph.find(left),
            graph.find(right),
            "congruent nodes merge after union and rebuild"
        );
    }

    #[test]
    fn constant_analysis_tracks_unions() {
        let mut graph = EGraph::with_capacity(8);
        let a = const_node(&mut graph, 5);
        let b = const_node(&mut graph, 7);
        assert_eq!(graph.class_constant(a), Some(ConstValue::Known(5)));
        graph.union(a, b).expect("union");
        let root = graph.find(a);
        assert_eq!(
            graph.class_constant(root),
            Some(ConstValue::Contradiction),
            "unioning different constants is reported, never hidden"
        );
    }

    #[test]
    fn capacity_exhaustion_is_reported() {
        let mut graph = EGraph::with_capacity(1);
        graph
            .add_node(
                Symbol::Const {
                    kind: TypeKind::U8,
                    bits: 1,
                },
                &[],
            )
            .expect("first fits");
        let error = graph
            .add_node(
                Symbol::Const {
                    kind: TypeKind::U8,
                    bits: 2,
                },
                &[],
            )
            .expect_err("capacity 1");
        assert_eq!(error.capacity, 1);
    }

    #[test]
    fn find_is_deterministic_under_unions() {
        let mut graph = EGraph::with_capacity(8);
        let a = const_node(&mut graph, 1);
        let b = const_node(&mut graph, 2);
        let c = const_node(&mut graph, 3);
        graph.union(b, c).expect("union");
        graph.union(a, c).expect("union");
        assert_eq!(graph.find(a), graph.find(b));
        assert_eq!(graph.find(b), graph.find(c));
        // The smallest class id roots the set.
        assert_eq!(graph.find(a), a);
    }
}
