//! `index.html` beside the pictures: plain HTML, nothing from the network.

use std::fmt::Write as _;
use std::path::Path;

use crate::run::{Capture, Config};
use crate::table::Group;

/// Escapes `text` for HTML.
fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#0b0d16;--fg:#e8e9f0;--muted:#9aa0b4;--card:#141827;--line:#262b40}
@media (prefers-color-scheme: light){:root{--bg:#f6f7fb;--fg:#151826;--muted:#5a6075;--card:#fff;--line:#dde0ea}}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.45 -apple-system,system-ui,sans-serif}
main{max-width:1800px;margin:0 auto;padding:24px 16px}
h1{font-size:22px;margin:0 0 6px}h2{font-size:18px;margin:32px 0 4px}
p.lead,p.intro{color:var(--muted);margin:0 0 16px;max-width:1100px}
.row{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:12px;margin:0 0 14px}
.row h3{font-size:15px;margin:0 0 2px;font-family:ui-monospace,Menlo,monospace}
.row p{color:var(--muted);font-size:13px;margin:0 0 8px}
.pair{display:grid;grid-template-columns:1fr 1fr;gap:12px}.one{display:grid;grid-template-columns:1fr 1fr;gap:12px}
@media (max-width:900px){.pair,.one{grid-template-columns:1fr}}
figure{margin:0}figcaption{color:var(--muted);font-size:12px;margin-top:4px;word-break:break-all}
img{width:100%;height:auto;border-radius:6px;border:1px solid var(--line);display:block}
";

/// Writes `<out>/index.html` for `captures`. `commit` names what was drawn; `mock` says whether
/// the mock's pictures were copied into `<out>/mock/`.
pub(crate) fn write(
    out: &Path,
    cfg: &Config,
    captures: &[Capture],
    commit: &str,
    mock: bool,
) -> std::io::Result<()> {
    let mut h = String::new();
    let _ = write!(
        h,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Architecture captures</title><style>{STYLE}</style></head><body><main>\
         <h1>Architecture view: off-screen captures</h1><p class=\"lead\">Drawn from {} \
         by the capture harness <code>examples/arch_shots</code> of gitaverse-desktop: GPUI's \
         HeadlessAppContext with Core Text and the Metal headless renderer draws the desktop \
         window off screen (no window, no screen; it works with the screen locked), at scale \
         2, and every state is set through the store's actions on a fake clock. {} pictures. \
         Left: the capture. Right, where the table names one: the approved mock's picture of \
         the same state.</p>",
        esc(commit),
        captures.len()
    );
    if let Some((w, h2)) = cfg.size {
        let _ = write!(
            h,
            "<p class=\"lead\">Every picture at a window of {w} x {h2} (--size).</p>"
        );
    }
    for group in Group::ALL {
        let in_group: Vec<&Capture> = captures.iter().filter(|c| c.state.group == group).collect();
        if in_group.is_empty() {
            continue;
        }
        let _ = write!(
            h,
            "<h2>{}</h2><p class=\"intro\">{}</p>",
            esc(group.title()),
            esc(group.intro())
        );
        for c in in_group {
            let file = c
                .path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let what = format!(
                "{} Window {} x {}; zoom: {}.",
                c.state.what,
                c.window.0,
                c.window.1,
                c.state.zoom.words()
            );
            let _ = write!(
                h,
                "<section class=\"row\"><h3>{}</h3><p>{}</p><div class=\"{}\">\
                 <figure><a href=\"{f}\"><img src=\"{f}\" alt=\"{a}\" loading=\"lazy\"></a>\
                 <figcaption>capture: {f}</figcaption></figure>",
                esc(&file),
                esc(&what),
                if c.state.mock.is_some() {
                    "pair"
                } else {
                    "one"
                },
                f = esc(&file),
                a = esc(c.state.what),
            );
            if let Some(m) = c.state.mock {
                if mock {
                    let _ = write!(
                        h,
                        "<figure><a href=\"mock/{m}\"><img src=\"mock/{m}\" alt=\"the mock: {m}\" \
                         loading=\"lazy\"></a><figcaption>mock: {m}</figcaption></figure>",
                        m = esc(m)
                    );
                } else {
                    let _ = write!(
                        h,
                        "<figure><figcaption>mock: {} (not copied: run with --mock)\
                         </figcaption></figure>",
                        esc(m)
                    );
                }
            }
            h.push_str("</div></section>");
        }
    }
    h.push_str("</main></body></html>\n");
    std::fs::write(out.join("index.html"), h)
}
