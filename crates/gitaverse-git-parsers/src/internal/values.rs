//! Validated conversions of git output fields to domain values. Port of `internal/values.ts`.
//!
//! A value git printed that does not satisfy the domain invariant is a `ParseError` of the parser
//! (not an `InvalidArgument` of the caller).

use gitaverse_domain::{Oid, RefName, RepoPath, RepoRelativePath};
use gitaverse_kernel::Result;

use super::errors::{Near, parse_error};

pub(crate) fn oid_value(parser: &'static str, text: &str, record: Option<usize>) -> Result<Oid> {
    Oid::parse(text)
        .map_err(|_| parse_error(parser, "invalid object id", record, Some(Near::Text(text))))
}

/// A space separated OID list (`%P`); empty text is an empty list.
pub(crate) fn oid_list_value(
    parser: &'static str,
    text: &str,
    record: Option<usize>,
) -> Result<Vec<Oid>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(' ')
        .map(|part| oid_value(parser, part, record))
        .collect()
}

pub(crate) fn ref_name_value(
    parser: &'static str,
    text: &str,
    record: Option<usize>,
) -> Result<RefName> {
    RefName::parse(text)
        .map_err(|_| parse_error(parser, "invalid ref name", record, Some(Near::Text(text))))
}

pub(crate) fn rel_path_value(
    parser: &'static str,
    text: &str,
    record: Option<usize>,
) -> Result<RepoRelativePath> {
    RepoRelativePath::parse(text).map_err(|_| {
        parse_error(
            parser,
            "invalid repository path",
            record,
            Some(Near::Text(text)),
        )
    })
}

pub(crate) fn repo_path_value(
    parser: &'static str,
    text: &str,
    record: Option<usize>,
) -> Result<RepoPath> {
    RepoPath::parse(text).map_err(|_| {
        parse_error(
            parser,
            "invalid absolute path",
            record,
            Some(Near::Text(text)),
        )
    })
}

#[cfg(test)]
mod tests {
    use gitaverse_kernel::ErrorCode;

    use super::*;
    use crate::test_util::{expect_parse_error, record_of};

    #[test]
    fn oid_value_accepts_sha1_sha256_and_reports_invalid_ids_as_parse_error() {
        assert!(oid_value("p", &"a".repeat(40), None).is_ok());
        assert!(oid_value("p", &"b".repeat(64), None).is_ok());
        let bad = expect_parse_error(oid_value("p", "xyz", Some(2)), "object id");
        assert_eq!(record_of(&bad), Some(2));
        let no_record = expect_parse_error(oid_value("p", "xyz", None), "object id");
        assert_eq!(record_of(&no_record), None);
    }

    #[test]
    fn oid_list_value_splits_on_spaces_empty_text_is_an_empty_list() {
        assert_eq!(oid_list_value("p", "", None).unwrap(), Vec::<Oid>::new());
        let two = oid_list_value("p", &format!("{} {}", "a".repeat(40), "b".repeat(40)), None);
        assert_eq!(two.unwrap().len(), 2);
        assert!(oid_list_value("p", &format!("{} nope", "a".repeat(40)), None).is_err());
    }

    #[test]
    fn ref_name_value_rel_path_value_and_repo_path_value_map_domain_failures_to_parse_error() {
        assert!(ref_name_value("p", "refs/heads/main", None).is_ok());
        let failures = [
            ref_name_value("p", "refs/heads/a..b", Some(1)).map(|_| ()),
            ref_name_value("p", "bad..name", None).map(|_| ()),
            rel_path_value("p", "../escape", Some(1)).map(|_| ()),
            rel_path_value("p", "", None).map(|_| ()),
            repo_path_value("p", "relative/path", Some(1)).map(|_| ()),
            repo_path_value("p", "relative", None).map(|_| ()),
        ];
        for r in failures {
            assert_eq!(r.unwrap_err().code(), ErrorCode::ParseError);
        }
        assert!(rel_path_value("p", "dir/file name.txt", None).is_ok());
        assert!(repo_path_value("p", "C:\\repo", None).is_ok());
    }
}
