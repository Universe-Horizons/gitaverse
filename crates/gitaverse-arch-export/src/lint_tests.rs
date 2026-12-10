//! Unit tests of `lint`: a good block of each kind passes, and one bad block per rule gives
//! exactly that issue.

use super::*;

fn doc(block: &str) -> String {
    format!("# Title\n\nText.\n\n```mermaid\n{block}```\n\nMore text.\n")
}

fn rules(block: &str) -> Vec<(u32, u32, &'static str)> {
    lint(&doc(block))
        .into_iter()
        .map(|i| (i.block, i.line, i.rule))
        .collect()
}

const GOOD_FLOWCHART: &str = "flowchart LR
  subgraph g_system[\"shop\"]
    a[\"api<br/>API\"]
    b[(\"db<br/>Database\")]
  end
  c{{\"Stripe<br/>External\"}}
  d([\"User<br/>Actor\"])
  classDef k_service fill:#111111,stroke:#222222,stroke-width:1.5px,color:#333333;
  classDef removed fill:#444444,stroke:#555555,stroke-width:2px,stroke-dasharray:2 3,color:#666666;
  class a k_service;
  class b removed;
  class c k_service;
  class d k_service;
  d -.->|\"places orders\"| a
  a -->|\"reads\"| b
  a --> c
  d ~~~ c
  linkStyle 0,3 stroke:#777777,stroke-width:2.5px;
";

#[test]
fn good_blocks_have_no_issue() {
    assert_eq!(rules(GOOD_FLOWCHART), Vec::new());
    assert_eq!(
        rules(
            "sequenceDiagram\n  participant a as A\n  a->>a: x\n  alt c\n    a-->>a: y\n  else d\n    a-)a: z\n  end\n  loop r\n    a->>a: q\n  end\n  opt o\n    Note over a: n\n  end\n"
        ),
        Vec::new()
    );
    assert_eq!(
        rules(
            "erDiagram\n  Order {\n    Int id PK\n  }\n  Product\n  Order }o--|| Product : \"has\"\n"
        ),
        Vec::new()
    );
    assert_eq!(lint("no blocks at all"), Vec::new());
}

#[test]
fn an_unknown_keyword_is_reported() {
    assert_eq!(
        rules("flowchat LR\n  a --> b\n"),
        vec![(1, 1, RULE_KEYWORD)]
    );
    assert_eq!(rules("\n"), vec![(1, 1, RULE_KEYWORD)]);
}

#[test]
fn unbalanced_blocks_are_reported() {
    assert_eq!(
        rules("flowchart LR\n  subgraph g[\"x\"]\n    a[\"a\"]\n"),
        vec![(1, 3, RULE_BALANCE)]
    );
    assert_eq!(
        rules("flowchart LR\n  a --> b\n  end\n"),
        vec![(1, 3, RULE_BALANCE)]
    );
    assert_eq!(
        rules("sequenceDiagram\n  alt x\n    a->>b: m\n"),
        vec![(1, 3, RULE_BALANCE)]
    );
    assert_eq!(
        rules("sequenceDiagram\n  opt x\n  else y\n  end\n"),
        vec![(1, 3, RULE_BALANCE)]
    );
    assert_eq!(
        rules("sequenceDiagram\n  end\n"),
        vec![(1, 2, RULE_BALANCE)]
    );
    assert_eq!(
        rules("erDiagram\n  A {\n    Int id\n"),
        vec![(1, 3, RULE_BALANCE)]
    );
}

#[test]
fn bad_node_ids_are_reported() {
    assert_eq!(
        rules("flowchart LR\n  my-node[\"x\"]\n"),
        vec![(1, 2, RULE_NODE_ID)]
    );
    assert_eq!(
        rules("flowchart LR\n  a --> 2b\n"),
        vec![(1, 2, RULE_NODE_ID)]
    );
    assert_eq!(
        rules("erDiagram\n  Or-der {\n  }\n"),
        vec![(1, 2, RULE_NODE_ID)]
    );
}

#[test]
fn a_raw_quote_in_a_label_is_reported() {
    assert_eq!(
        rules("flowchart LR\n  a[\"say \"hi\"\"]\n"),
        vec![(1, 2, RULE_QUOTE)]
    );
    assert_eq!(
        rules("flowchart LR\n  a --> |\"x\"y\"| b\n"),
        vec![(1, 2, RULE_QUOTE)]
    );
}

#[test]
fn a_label_that_starts_like_a_list_item_is_reported() {
    assert_eq!(
        rules("flowchart LR\n  a -->|\"+ new link\"| b\n"),
        vec![(1, 2, RULE_LIST)]
    );
    assert_eq!(
        rules("flowchart LR\n  a[\"- gone\"]\n"),
        vec![(1, 2, RULE_LIST)]
    );
    assert_eq!(
        rules("flowchart LR\n  a -->|\"#43; new link\"| b\n  c[\"− removed\"]\n"),
        vec![]
    );
}

#[test]
fn an_undefined_class_is_reported() {
    assert_eq!(
        rules("flowchart LR\n  a[\"a\"]\n  class a k_nowhere;\n"),
        vec![(1, 3, RULE_CLASS)]
    );
    assert_eq!(
        rules("flowchart LR\n  a[\"a\"]:::k_nowhere\n"),
        vec![(1, 2, RULE_CLASS)]
    );
}

#[test]
fn a_colour_that_is_not_six_hex_digits_is_reported() {
    for bad in ["#FFF", "red", "#GGGGGG", "#1234567"] {
        let block = format!(
            "flowchart LR\n  a[\"a\"]\n  classDef k fill:{bad},stroke:#000000;\n  class a k;\n"
        );
        assert_eq!(rules(&block), vec![(1, 3, RULE_COLOR)], "{bad}");
    }
}

#[test]
fn a_link_style_past_the_links_is_reported() {
    assert_eq!(
        rules("flowchart LR\n  a --> b\n  linkStyle 1 stroke:#777777;\n"),
        vec![(1, 3, RULE_LINK_STYLE)]
    );
    assert_eq!(
        rules("flowchart LR\n  a --> b\n  linkStyle x stroke:#777777;\n"),
        vec![(1, 3, RULE_LINK_STYLE)]
    );
    assert_eq!(
        rules("flowchart LR\n  a --> b\n  linkStyle default stroke:#777777;\n"),
        Vec::new()
    );
}

#[test]
fn a_block_over_the_limit_is_reported() {
    let mut block = String::from("flowchart LR\n");
    while block.len() <= MAX_BLOCK_CHARS {
        block.push_str("  a[\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"]\n");
    }
    assert_eq!(rules(&block), vec![(1, 1, RULE_SIZE)]);
}

#[test]
fn blocks_are_counted_from_one() {
    let text = format!(
        "```mermaid\nflowchart LR\n  a --> b\n```\n\n```rust\nfn main() {{}}\n```\n\n{}",
        doc("flowchat\n")
    );
    let issues = lint(&text);
    assert_eq!(issues.len(), 1);
    assert_eq!((issues[0].block, issues[0].rule), (2, RULE_KEYWORD));
}
