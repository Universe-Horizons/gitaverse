//! Helpers of the unit tests (port of `__fixtures__/render.ts`).

use gitaverse_kernel::{AppError, MessageParam};

/// The English text of an error with its `{params}` filled in.
pub(crate) fn render(e: &AppError) -> String {
    let message = e.message();
    let mut out = String::new();
    let mut rest = message.fallback.as_ref();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close)
                if after[..close]
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_') =>
            {
                let name = &after[..close];
                match message.param(name) {
                    Some(MessageParam::Text(t)) => out.push_str(t),
                    Some(MessageParam::Number(n)) => out.push_str(&n.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
