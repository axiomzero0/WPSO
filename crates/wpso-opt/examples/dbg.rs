//! Debug harness for the optimizer; not part of the deliverable.
fn main() {
    let text = std::fs::read_to_string(std::env::args().nth(1).expect("input file")).expect("read");
    let module = wpso_tir::parse::Parser::new(&text).parse().expect("parse");
    let report = wpso_tir::verify::Verifier::new(&module).verify();
    assert!(report.is_ok(), "{:?}", report.errors);
    let (optimized, job_report) =
        wpso_opt::report::optimize(&module, &wpso_core::config::JobConfig::default());
    println!("{}", job_report.render());
    println!("==== OUTPUT ====");
    print!("{}", wpso_tir::print::print_module(&optimized));
}
