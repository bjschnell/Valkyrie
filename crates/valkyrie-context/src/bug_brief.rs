//! What a bug's launch brief says beyond any other's (backlog #735).

/// What a bug's brief adds (backlog #735): the order its proof has to come in, which
/// is too late to ask for once the fix is in, and the way out when there's no bug to
/// be found.
pub const BUG: &str = "\nThis is a bug, so record the test that shows it before you fix it: `valk todo step failing-test -- <the command for that one test>`, and once it's fixed the same command again with `valk todo step tests -- <command>`. If a test can't cover it, say why in a line with `valk todo step failing-test --skip \"<why>\"`. If you can't reproduce it, stop there and record what you tried with `valk todo step reproduce --couldnt \"<what you tried>\"`: that brings it back to me.\n";
