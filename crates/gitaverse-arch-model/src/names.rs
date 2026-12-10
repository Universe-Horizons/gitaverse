//! Names in place of element ids in the text of an attribute value.
//!
//! The diff writes some attribute values with element ids in them; the export and the view
//! model both show those values to a person, so both call [`with_names`].

/// `value` (an attribute value of the diff, which writes some values with element ids in them:
/// an environment's deployments, a pipeline's jobs, a job's needs and environment, the
/// reference of an entity's field, a flow's steps) with each id of `names` replaced by its
/// name. An id is read only where it starts the value or follows a character that no id holds
/// (white space, a comma, a semicolon, a parenthesis); `names` comes longest first, so
/// `ctr:a#api-admin` is not read as `ctr:a#api`. An id `names` does not hold stays as it is.
#[must_use]
pub fn with_names(value: &str, names: &[(String, String)]) -> String {
    let mut out = String::with_capacity(value.len());
    let mut at_boundary = true;
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        if at_boundary
            && let Some((id, name)) = names
                .iter()
                .find(|(id, _)| !id.is_empty() && rest.starts_with(id.as_str()))
        {
            out.push_str(name);
            rest = rest.get(id.len()..).unwrap_or("");
            at_boundary = false;
            continue;
        }
        out.push(c);
        rest = rest.get(c.len_utf8()..).unwrap_or("");
        at_boundary = c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')');
    }
    out
}

#[cfg(test)]
#[path = "names_tests.rs"]
mod tests;
