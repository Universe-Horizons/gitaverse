//! The helper case of `integrations/issues.test.ts` (`resolveMe`, `checkNumber` are
//! crate-internal; the service cases are in `tests/issues.rs`).

use gitaverse_kernel::ErrorCode;
use gitaverse_ports::HostedIssueQuery;

use super::*;

fn q(assignee: Option<&str>, author: Option<&str>) -> HostedIssueQuery {
    HostedIssueQuery {
        assignee: assignee.map(str::to_owned),
        author: author.map(str::to_owned),
        ..HostedIssueQuery::default()
    }
}

#[test]
fn helpers_resolve_me_and_check_number() {
    assert_eq!(
        resolve_me(&q(Some("@me"), Some("x")), Some("ann")).unwrap(),
        q(Some("ann"), Some("x"))
    );
    assert_eq!(
        resolve_me(&q(None, Some("@me")), Some("ann")).unwrap(),
        q(None, Some("ann"))
    );
    assert_eq!(resolve_me(&q(None, None), None).unwrap(), q(None, None));
    assert_eq!(
        resolve_me(&q(None, Some("@me")), None).unwrap_err().code(),
        ErrorCode::AuthFailed
    );
    assert_eq!(check_number(5).unwrap(), 5);
    // TS `Infinity`: the largest u64 is above 2^53 - 1.
    assert_eq!(
        check_number(u64::MAX).unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
}
