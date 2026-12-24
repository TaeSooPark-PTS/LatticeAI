//! Memory has a hard limit. This is a process of its own, because it is spent afterwards.

use std::time::Duration;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use smt_z3_pack::language::Names;
use smt_z3_pack::problem::{Problem, Rule, Sort, Variable};
use smt_z3_pack::solve::{spent, Answer, Limits, Reason, Session};
use smt_z3_pack::SmtZ3;

#[test]
fn too_little_memory_gives_no_answer() -> PackResult<()> {
    let host = MemoryHost::for_pack::<SmtZ3>()?;
    let variables: Vec<Variable> = (0..60)
        .map(|n| Variable {
            name: format!("새{n}"),
            sort: Sort::Whole,
            least: Some(num_rational::BigRational::from_integer(1.into())),
            most: Some(num_rational::BigRational::from_integer(59.into())),
        })
        .collect();
    let all: Vec<&str> = variables.iter().map(|bird| bird.name.as_str()).collect();
    let term = Names::new(&variables)?.rule(&format!("distinct({})", all.join(", ")))?;
    let rules = vec![Rule {
        name: "모두 다름".into(),
        term,
    }];
    let session = Session::new(Limits {
        time: Duration::from_secs(60),
        memory_mib: 24,
        steps: None,
    });
    let answer = session.ask(&host, &Problem { variables, rules })?;
    assert_eq!(answer, Answer::Unknown(Reason::Memory));
    assert!(spent());
    Ok(())
}
