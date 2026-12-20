use super::*;
use api::exports::wormation::node::node::Guest;
use operations::Plan;

// Exercise the guest entry point with scripted host replies. Unexpected HTTP
// calls panic, and each invocation must consume exactly its expected replies.
pub(super) mod host {
    use super::*;
    pub use api::host::{HttpRequest, HttpResponse};
    use std::{cell::RefCell, collections::VecDeque};

    thread_local! {
        pub static REPLIES: RefCell<VecDeque<HttpResponse>> = const { RefCell::new(VecDeque::new()) };
    }

    pub fn render(key: &str, _: &Source) -> Result<String, String> {
        Ok(match key {
            "page" => "1",
            "title" => "\"Draft\"",
            _ => panic!("unexpected field: {key}"),
        }
        .into())
    }

    pub fn http_fetch(request: &HttpRequest) -> Result<HttpResponse, String> {
        assert_eq!(request.timeout_ms, 30_000);
        assert_eq!(request.max_response_bytes as usize, MAX_REPLY_BYTES);
        if request.method == "POST" {
            let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body, json!({"title":"Draft","status":"draft"}));
        }
        Ok(REPLIES.with_borrow_mut(|queue| queue.pop_front().expect("unexpected HTTP call")))
    }
}

fn reply(body: Value, total: Option<u64>) -> host::HttpResponse {
    host::HttpResponse {
        status: 200,
        body: serde_json::to_vec(&body).unwrap(),
        headers: total
            .into_iter()
            .map(|n| ("X-WP-TotalPages".into(), n.to_string()))
            .collect(),
    }
}

fn execute(
    mut config: Value,
    batch: BatchWindow,
    count: usize,
    collect: bool,
    replies: Vec<host::HttpResponse>,
) -> Result<Vec<Outcome>, NodeError> {
    config["siteOrigin"] = json!("https://example.org");
    host::REPLIES.set(replies.into());
    let result = WordPress::execute(
        KIND.into(),
        Context {
            config: config.to_string(),
            batch: Some(batch),
            resumed: false,
            inputs: vec![PortItems {
                port: "main".into(),
                items: json!(vec![json!({}); count]).to_string(),
            }],
            collect_item_errors: collect,
            node_id: "read".into(),
            run_id: "test".into(),
        },
    );
    assert!(
        host::REPLIES.with_borrow(|r| r.is_empty()),
        "missing HTTP calls"
    );
    match result? {
        NodeResult::Output(rows) => Ok(rows),
        _ => panic!("unexpected suspension"),
    }
}

fn run(config: Value, replies: Vec<host::HttpResponse>) -> Vec<Outcome> {
    execute(
        config,
        BatchWindow {
            offset: 0,
            total: 1,
        },
        1,
        false,
        replies,
    )
    .unwrap()
}

fn items(rows: &[Outcome]) -> Vec<(u32, Value)> {
    rows.iter()
        .map(|row| {
            let Outcome::Item(item) = row else {
                panic!("{row:?}")
            };
            let source = item.origin.as_ref().unwrap();
            assert_eq!((&item.port[..], &source.port[..]), ("main", "main"));
            (source.index, serde_json::from_str(&item.item).unwrap())
        })
        .collect()
}

fn post(id: u64) -> Value {
    json!({"id":id,"link":"https://example.org/post","title":{"rendered":"<b>T</b>"},
        "content":{"rendered":"Body<script>hidden</script>"},"password":"hidden"})
}

fn projected(id: u64) -> Value {
    json!({"id":id,"link":"https://example.org/post","title":"T","content":"Body"})
}

#[test]
fn grouped_page_is_static_list_only_and_strict() {
    let schema = wormation_plugin_sdk::forms::schema(schema::fields()).unwrap();
    let fields = schema["fields"].as_array().unwrap();
    let field = fields.iter().find(|f| f["name"] == "groupedPage").unwrap();
    assert_eq!(field["type"], "boolean");
    assert_eq!(field["widget"], "checkbox");
    assert_eq!(field["default"], false);
    assert_eq!(field["runtimeExpression"], false);
    assert_eq!(
        field["showIf"]["operation"],
        json!([
            "find",
            "findPages",
            "findUsers",
            "findCategories",
            "findTags"
        ])
    );
    for bad in [json!("false"), json!(1), Value::Null] {
        assert!(matches!(
            execute(
                json!({"groupedPage":bad}),
                BatchWindow {
                    offset: 0,
                    total: 1
                },
                1,
                false,
                vec![]
            ),
            Err(NodeError::Config(_))
        ));
    }
    for op in ["get", "updatePost", "createPost"] {
        assert!(
            Plan::new(
                op,
                &json!({"groupedPage":"ignored","postId":"7","credential":{}}),
                1
            )
            .is_ok()
        );
    }
}

#[test]
fn lists_preserve_order_duplicates_and_safe_fields() {
    for (operation, key) in [
        ("find", "posts"),
        ("findPages", "pages"),
        ("findUsers", "users"),
        ("findCategories", "categories"),
        ("findTags", "tags"),
    ] {
        let mut row = post(7);
        row["name"] = json!("A &amp; B");
        row["slug"] = json!("slug");
        let expected = match key {
            "posts" | "pages" => projected(7),
            "users" => json!({"id":7,"link":row["link"],"name":"A & B","slug":"slug"}),
            _ => json!({"id":7,"name":"A & B","slug":"slug"}),
        };
        let config = json!({"operation":operation,"groupedPage":false});
        let rows = run(config, vec![reply(json!([row, row]), Some(2))]);
        assert_eq!(items(&rows), [(0, expected.clone()), (0, expected.clone())]);
        let grouped = json!({"operation":operation,"groupedPage":true});
        let rows = run(grouped.clone(), vec![reply(json!([row]), Some(2))]);
        assert_eq!(items(&rows), [(0, json!({(key):[expected],"nextPage":2}))]);
        let rows = run(grouped, vec![reply(json!([]), Some(0))]);
        assert_eq!(items(&rows), [(0, json!({(key):[],"nextPage":null}))]);
    }
    let pages = || {
        vec![
            reply(json!([post(3), post(1)]), Some(2)),
            reply(json!([post(3)]), Some(2)),
        ]
    };
    let rows = run(json!({"pagination":"all"}), pages());
    assert_eq!(
        items(&rows),
        [(0, projected(3)), (0, projected(1)), (0, projected(3))]
    );
    let rows = run(json!({"pagination":"all","groupedPage":true}), pages());
    assert_eq!(
        items(&rows),
        [(
            0,
            json!({"posts":[projected(3),projected(1),projected(3)],"nextPage":null})
        )]
    );
    assert!(run(json!({"pagination":"all"}), vec![reply(json!([]), Some(0))]).is_empty());
}

#[test]
fn writes_keep_direct_receipts_and_ignore_grouping() {
    let config = json!({"operation":"createPost","credential":{"url":"https://example.org","type":"basic"},
        "title":"Draft","groupedPage":"ignored"});
    let receipt = json!({"id":1,"status":"draft","slug":"draft","link":"https://example.org/post"});
    assert_eq!(
        items(&run(config, vec![reply(receipt.clone(), None)])),
        [(0, receipt)]
    );
}

#[test]
fn bad_pages_fail_the_input_atomically() {
    let first = || reply(json!([post(1)]), Some(2));
    let mut duplicate = first();
    duplicate
        .headers
        .push(("x-wp-totalpages".into(), "3".into()));
    for replies in [
        vec![duplicate],
        vec![reply(json!([post(1)]), Some(0))],
        vec![first(), reply(json!([post(2)]), Some(3))],
        vec![first(), reply(json!([post(2)]), Some(1))],
        vec![first(), reply(json!([]), Some(2))],
        vec![first(), reply(json!([post(2)]), None)],
        vec![first(), reply(json!([post(2), null]), Some(2))],
        vec![first(), reply(json!({"posts":[]}), Some(2))],
    ] {
        let rows = run(json!({"pagination":"all"}), replies);
        assert!(
            matches!(&rows[..],[Outcome::Failure(e)] if e.origin.index==0 && e.origin.port=="main")
        );
    }
}

#[test]
fn origins_span_empty_inputs_failures_and_windows() {
    let mut replies: Vec<_> = (0..15).map(|_| reply(json!([]), Some(0))).collect();
    replies[1] = reply(json!([post(1), post(2)]), Some(1));
    replies[14] = reply(json!([post(3)]), Some(1));
    let rows = execute(
        json!({}),
        BatchWindow {
            offset: 0,
            total: 17,
        },
        15,
        true,
        replies,
    )
    .unwrap();
    assert_eq!(
        items(&rows),
        [(1, projected(1)), (1, projected(2)), (14, projected(3))]
    );
    let invalid = || reply(json!([post(4), false]), Some(1));
    let good = || reply(json!([post(5), post(6)]), Some(1));
    let batch = BatchWindow {
        offset: 15,
        total: 17,
    };
    let rows = execute(json!({}), batch, 2, true, vec![good(), invalid()]).unwrap();
    assert_eq!(items(&rows[..2]), [(15, projected(5)), (15, projected(6))]);
    assert!(
        matches!(&rows[2..],[Outcome::Failure(e)] if e.origin.index==16 && e.origin.port=="main")
    );
    let rows = execute(json!({}), batch, 2, false, vec![invalid()]).unwrap();
    assert!(matches!(&rows[..],[Outcome::Failure(e)] if e.origin.index==15));
}

#[test]
fn all_pages_enforces_page_row_and_projected_byte_limits() {
    let config = json!({"pagination":"all","pageSize":25,"operation":"findUsers"});
    let user = json!({"id":1,"name":"N","link":"https://example.org","slug":"u"});
    let pages = |total| {
        (0..40)
            .map(|_| reply(json!(vec![&user; 25]), Some(total)))
            .collect()
    };
    assert_eq!(run(config.clone(), pages(40)).len(), 1000);
    let large = |replies| {
        let rows = run(config.clone(), replies);
        assert!(matches!(&rows[..],[Outcome::Failure(e)] if e.message.contains("exceeds limits")));
    };
    large(pages(41));
    large(vec![reply(json!([user]), Some(101))]);
    let overhead = json!({"users":[user,user],"nextPage":null})
        .to_string()
        .len();
    let page = |len| {
        let mut row = user.clone();
        row["slug"] = json!("u".repeat(len + 1));
        reply(json!([row]), Some(2))
    };
    let remaining = MAX_REPLY_BYTES - overhead;
    let two = |extra| vec![page(remaining / 2), page(remaining - remaining / 2 + extra)];
    assert_eq!(run(config.clone(), two(0)).len(), 2);
    large(two(1));
}

#[test]
fn output_budget_counts_escaped_json_and_window_separators() {
    let mut budget = Budget {
        items: MAX_OUTPUT_ITEMS - 1,
        bytes: 10_000_000,
    };
    assert!(budget.encode(vec![json!({}), json!({})]).is_err());
    assert!(budget.encode(vec![json!({})]).is_ok());
    assert!(budget.encode(vec![]).is_ok());
    assert!(budget.encode(vec![json!({})]).is_err());

    let config = json!({"operation":"findTags"});
    // Sixteen 1 MiB slots, counting commas and the two array delimiters.
    let slot = MAX_OUTPUT_BYTES / 16;
    let tag_page = |bytes: usize| {
        let mut tag = json!({"id":7,"name":"N","slug":"é\n\""});
        let padding = bytes - tag.to_string().len();
        tag["slug"] = json!(format!("é\n\"{}", "x".repeat(padding)));
        reply(json!([tag]), None)
    };
    let replies = (0..15).map(|_| tag_page(slot - 1)).collect();
    execute(
        config.clone(),
        BatchWindow {
            offset: 0,
            total: 16,
        },
        15,
        false,
        replies,
    )
    .unwrap();
    assert_eq!(BUDGET.get().bytes, 15 * slot + 1);
    let batch = BatchWindow {
        offset: 15,
        total: 16,
    };
    let over = execute(config.clone(), batch, 1, true, vec![tag_page(slot - 1)]);
    assert!(matches!(over, Err(NodeError::Execution(e)) if e.contains("16 MiB")));
    execute(config, batch, 1, false, vec![tag_page(slot - 2)]).unwrap();
    assert_eq!(BUDGET.get().bytes, MAX_OUTPUT_BYTES);
    run(json!({}), vec![reply(json!([]), Some(0))]);
    assert_eq!(BUDGET.get().bytes, 2);
}

#[test]
fn subdirectory_and_credential_must_match() {
    let url = "https://example.org:9443/blog";
    for candidate in [
        url,
        "https://example.org/blog",
        "https://example.org:9443/blog2",
        "https://example.org:9443/a/../blog",
        "http://example.org:9443/blog",
    ] {
        assert_eq!(
            site(&json!({"siteOrigin":candidate,"credential":{"type":"basic","url":url}})).is_ok(),
            candidate == url
        );
    }
}

#[test]
fn reject_unsafe_writes_before_rendering() {
    assert!(Plan::new("createPost", &json!({}), 1).is_err());
    assert!(
        Plan::new(
            "createPage",
            &json!({"credential":{},"status":"{{ $json.status }}"}),
            1
        )
        .is_err()
    );
    assert!(
        Plan::new(
            "createUser",
            &json!({"credential":{},"role":"administrator"}),
            1
        )
        .is_err()
    );
    assert!(Plan::new("updateUser", &json!({"credential":{},"userId":""}), 1).is_err());
}

#[test]
fn only_all_pages_reserves_a_hundred_requests() {
    for name in ["find", "findPages", "findUsers"] {
        let all = json!({"pagination":"all"});
        assert!(Plan::new(name, &all, 10).is_ok());
        assert!(Plan::new(name, &all, 11).is_err());
        assert!(Plan::new(name, &json!({}), 1024).is_ok());
    }
}

#[test]
fn projection_filters_hidden_content_and_invalid_links() {
    assert_eq!(
        plain_text("<p>A &amp; B</p><script>drop</script><div>C</div>"),
        "A & B C"
    );
    let post:Post=serde_json::from_value(json!({"id":1,"link":"https://name:secret@example.org","title":{"rendered":"title"},"content":{"rendered":"body"}})).unwrap();
    assert!(post.into_item().is_err());
}
