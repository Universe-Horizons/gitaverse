use super::*;

#[test]
fn blocks_have_their_labels_attributes_and_lines() {
    let text = "# Storage\nprovider \"aws\" {\n  region = \"eu-west-1\"\n}\n\nresource \"aws_s3_bucket\" \"assets\" {\n  bucket = \"shop-${var.env}\"\n  force_destroy = true\n  tags = { Name = \"x\" }\n}\n";
    let blocks = scan(text);
    assert_eq!(blocks.len(), 2);
    let provider = &blocks[0];
    assert_eq!(provider.kind, "provider");
    assert_eq!(provider.labels, ["aws"]);
    assert_eq!((provider.first, provider.last), (2, 4));
    assert_eq!(provider.literal("region"), Some("eu-west-1"));
    let bucket = &blocks[1];
    assert_eq!(bucket.labels, ["aws_s3_bucket", "assets"]);
    assert_eq!((bucket.first, bucket.last), (6, 10));
    assert_eq!(
        bucket.literal("bucket"),
        None,
        "an interpolation is no literal"
    );
    assert_eq!(bucket.literal("force_destroy"), Some("true"));
    assert_eq!(bucket.literal("tags"), None);
    assert_eq!(bucket.blocks.len(), 0, "a map value is no block");
}

#[test]
fn nested_blocks_are_read_and_braces_in_strings_and_comments_are_not() {
    let text = r#"terraform {
  required_providers {
    aws = { source = "hashicorp/aws" }
  }
  backend "s3" {
    bucket = "state" # } not a brace
    key    = "a/{b}/c" // { nor this
    /* } { */
  }
}
resource "aws_ecs_service" "api" {
  name = "${format("%s-{%s}", "api", "x")}"
  dynamic "load_balancer" {
    for_each = var.lbs
    content {
      container_port = 8080
    }
  }
}
"#;
    let blocks = scan(text);
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    let terraform = &blocks[0];
    assert_eq!((terraform.first, terraform.last), (1, 10));
    assert_eq!(terraform.blocks.len(), 2);
    let backend = &terraform.blocks[1];
    assert_eq!(backend.kind, "backend");
    assert_eq!(backend.label(0), "s3");
    assert_eq!(backend.literal("bucket"), Some("state"));
    assert_eq!(backend.literal("key"), Some("a/{b}/c"));
    assert_eq!((backend.first, backend.last), (5, 9));
    let service = &blocks[1];
    assert_eq!((service.first, service.last), (11, 19));
    assert_eq!(service.literal("name"), None);
    let dynamic = &service.blocks[0];
    assert_eq!(dynamic.label(0), "load_balancer");
    assert_eq!(dynamic.blocks[0].literal("container_port"), Some("8080"));
}

#[test]
fn a_heredoc_is_read_to_its_marker_whatever_it_holds() {
    let text = "resource \"aws_iam_policy\" \"p\" {\n  policy = <<-EOT\n    { \"Statement\": [ { \"Effect\": \"Allow\" } ] }\n    }}} resource \"x\" \"y\" {\n    EOT\n  name = \"after\"\n}\n\nresource \"aws_sqs_queue\" \"jobs\" {\n  delay = 0\n}\n";
    let blocks = scan(text);
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert_eq!((blocks[0].first, blocks[0].last), (1, 7));
    assert_eq!(blocks[0].literal("policy"), None);
    assert_eq!(blocks[0].literal("name"), Some("after"));
    assert_eq!(blocks[1].labels, ["aws_sqs_queue", "jobs"]);
    assert_eq!((blocks[1].first, blocks[1].last), (9, 11));
}

#[test]
fn a_heredoc_without_its_marker_runs_to_the_end() {
    let blocks = scan("locals {\n  x = <<EOF\n  }\nresource \"a\" \"b\" {}\n");
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].kind, "locals");
    assert_eq!(blocks[0].blocks.len(), 0);
}

#[test]
fn escapes_and_operators_keep_their_meaning() {
    let blocks = scan(
        "x \"a\" {\n  s = \"say \\\"hi\\\"\"\n  t = \"$${not}\"\n  c = var.a == \"b\" ? 1 : 2\n  d = 1\n}\n",
    );
    let b = &blocks[0];
    assert_eq!(b.literal("s"), Some("say \"hi\""));
    assert_eq!(b.literal("t"), Some("${not}"));
    assert_eq!(b.literal("c"), None);
    assert_eq!(b.literal("d"), Some("1"));
}

#[test]
fn unbalanced_and_deep_text_never_panics() {
    let deep = "a {".repeat(100) + &"}".repeat(100);
    assert_eq!(scan(&deep).len(), 1);
    for text in [
        "}}}",
        "{{{",
        "\"",
        "<<",
        "<<EOF",
        "${",
        "x = \"${\"",
        "/*",
        "a b c {",
    ] {
        let _ = scan(text);
    }
}
