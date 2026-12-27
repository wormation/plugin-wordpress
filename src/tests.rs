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
        pub static VALUES: RefCell<Value> = const { RefCell::new(Value::Null) };
        pub static URLS: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    }

    pub fn render(key: &str, _: &Source) -> Result<String, String> {
        if let Some(value) = VALUES.with_borrow(|values| values.get(key).cloned()) {
            return Ok(value.to_string());
        }
        Ok(match key {
            "page" => "1",
            "title" => "\"Draft\"",
            _ => panic!("unexpected field: {key}"),
        }
        .into())
    }

    pub fn http_fetch(request: &HttpRequest) -> Result<HttpResponse, String> {
        URLS.with_borrow_mut(|urls| urls.push(request.url.clone()));
        assert_eq!(
            request.timeout_ms,
            if request.method == "POST" {
                29_000
            } else {
                30_000
            }
        );
        assert_eq!(request.max_response_bytes as usize, MAX_REPLY_BYTES);
        if request.method == "POST" {
            let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
            assert_eq!(body, json!({"title":"Draft","status":"draft"}));
        }
        Ok(REPLIES.with_borrow_mut(|queue| queue.pop_front().expect("unexpected HTTP call")))
    }

    pub fn upload(
        req: &HttpRequest,
        source: &Source,
        id: &str,
        meta: &str,
    ) -> Result<HttpResponse, String> {
        assert_eq!(req.method, "POST");
        assert_eq!(req.max_response_bytes, 65536);
        assert_eq!(req.timeout_ms, 29_000);
        assert!(req.body.is_none() && req.headers.is_empty());
        assert!(
            req.url
                .starts_with("https://example.org:9443/blog/wp-json/wp/v2/media?_fields=")
        );
        assert_eq!(source.port, "main");
        assert_eq!(
            id,
            uuid::Uuid::from_u128(1 + source.index as u128).to_string()
        );
        assert_eq!(
            serde_json::from_str::<Value>(meta).unwrap(),
            json!({
                "format":"form-data","field":"file","filename":"été.png","mediaType":"image/png"
            })
        );
        Ok(REPLIES.with_borrow_mut(|queue| queue.pop_front().expect("unexpected upload")))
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
    config["credential"] = json!({"type":"basic","url":"https://example.org"});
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
            "findTags",
            "findMedia"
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
        let config = json!({"resource":key,"operation":operation,"groupedPage":false});
        let rows = run(config, vec![reply(json!([row, row]), Some(2))]);
        assert_eq!(items(&rows), [(0, expected.clone()), (0, expected.clone())]);
        let grouped = json!({"resource":key,"operation":operation,"groupedPage":true});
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
fn forbidden_pages_use_safe_response_specific_guidance() {
    for (content_type, body, expected) in [
        (
            "Text/HTML; charset=utf-8",
            "<html>private-detail</html>",
            "HTML access denial",
        ),
        (
            "application/json",
            r#"{"code":"rest_cannot_read","message":"private-detail"}"#,
            "permissions for this resource",
        ),
        (
            "application/json",
            r#"{"code":"rest_not_logged_in"}"#,
            "Authorization header forwarding",
        ),
        (
            "application/json",
            r#"{"code":"private-detail"}"#,
            "REST API restrictions",
        ),
        ("text/plain", "private-detail", "REST API restrictions"),
    ] {
        let response = host::HttpResponse {
            status: 403,
            headers: vec![
                ("Content-Type".into(), content_type.into()),
                ("X-Debug".into(), "private-detail".into()),
            ],
            body: body.as_bytes().to_vec(),
        };
        let rows = run(
            json!({"resource":"pages","operation":"findPages"}),
            vec![response],
        );
        let [Outcome::Failure(error)] = rows.as_slice() else {
            panic!("expected one failure")
        };
        assert!(error.message.contains(expected));
        assert!(error.message.ends_with("(HTTP 403)"));
        assert!(!error.message.contains("private-detail"));
    }
}

#[test]
fn http_errors_distinguish_outages_and_uncertain_writes_without_leaking_details() {
    host::VALUES.set(json!({"filename":"été.png","contentType":"image/png"}));
    for (status, cause, uncertain) in [
        (401, "authentication failed", false),
        (404, "resource not found", false),
        (408, "timed out", true),
        (429, "throttled", false),
        (500, "unavailable", true),
        (503, "unavailable", true),
        (599, "unavailable", true),
    ] {
        let response = || host::HttpResponse {
            status,
            body: b"private-detail".to_vec(),
            headers: vec![("Retry-After".into(), "private-detail".into())],
        };
        let check = |rows: Vec<Outcome>, write| {
            let [Outcome::Failure(error)] = rows.as_slice() else {
                panic!("expected exactly one failure")
            };
            assert!(error.message.contains(cause));
            assert!(error.message.contains(&format!("HTTP {status}")));
            assert_eq!(
                error.message.contains(operations::UNCERTAIN),
                write && uncertain
            );
            assert!(!error.message.contains("private-detail"));
        };
        check(run(json!({}), vec![response()]), false);
        check(
            run(
                json!({"operation":"createPost","title":"Draft"}),
                vec![response()],
            ),
            true,
        );
        host::REPLIES.set([response()].into());
        check(upload(vec![file(0)], false).unwrap(), true);
        assert!(host::REPLIES.take().is_empty());
    }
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
    let config =
        json!({"resource":"users","pagination":"all","pageSize":25,"operation":"findUsers"});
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
    let mut grouped = config.clone();
    grouped["groupedPage"] = json!(true);
    let rows = run(grouped.clone(), two(0));
    let [Outcome::Item(group)] = rows.as_slice() else {
        panic!()
    };
    assert_eq!(group.item.len(), MAX_REPLY_BYTES);
    assert_eq!(items(&rows)[0].1["users"].as_array().unwrap().len(), 2);
    assert!(matches!(&run(grouped, two(1))[..], [Outcome::Failure(_)]));
}

#[test]
fn grouped_and_direct_pages_match_for_escaped_content() {
    let mut article = post(1);
    article["title"]["rendered"] = json!("  A\t &amp; B\n ");
    article["content"]["rendered"] = json!("  Café\u{a0}  \"guide\" \\ city\r\nwalk  ");
    let pages = || {
        vec![
            reply(json!([article]), Some(2)),
            reply(json!([post(2)]), Some(2)),
        ]
    };
    let direct = items(&run(json!({"pagination":"all"}), pages()));
    assert_eq!(direct[0].1["title"], "A & B");
    assert_eq!(direct[0].1["content"], "Café \"guide\" \\ city walk");
    let grouped = items(&run(
        json!({"pagination":"all","groupedPage":true}),
        pages(),
    ));
    assert_eq!(
        grouped[0].1,
        json!({"posts":[direct[0].1,direct[1].1],"nextPage":null})
    );
}

#[test]
fn output_budget_counts_escaped_json_and_window_separators() {
    let mut budget = Budget {
        items: MAX_OUTPUT_ITEMS - 1,
        bytes: 10_000_000,
    };
    assert!(budget.account(&["{}".into(), "{}".into()]).is_err());
    assert!(budget.account(&["{}".into()]).is_ok());
    assert!(budget.account(&[]).is_ok());
    assert!(budget.account(&["{}".into()]).is_err());

    let config = json!({"resource":"tags","operation":"findTags"});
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
    for kind in ["basic", "bearer"] {
        assert_eq!(
            site(&json!({"credential":{"type":kind,"url":url}}))
                .unwrap()
                .as_str(),
            url
        );
    }
    for auth in [
        Value::Null,
        json!(""),
        json!({"type":"other","url":url}),
        json!({"type":"basic"}),
    ] {
        assert!(site(&json!({"credential":auth,"siteOrigin":url})).is_err());
    }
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
            &json!({"resource":"pages","credential":{},"status":"{{ $json.status }}"}),
            1
        )
        .is_err()
    );
    assert!(
        Plan::new(
            "createUser",
            &json!({"resource":"users","credential":{},"role":"administrator"}),
            1
        )
        .is_err()
    );
    assert!(
        Plan::new(
            "updateUser",
            &json!({"resource":"users","credential":{},"userId":""}),
            1
        )
        .is_err()
    );
}

#[test]
fn validate_exported_forms_and_pairs() {
    use wormation_plugin_sdk::forms;
    let descriptors = WordPress::descriptors();
    assert_eq!(descriptors.len(), 2);
    for desc in descriptors {
        assert_eq!(desc.icon, "plugin:wordpress");
        assert!(desc.config_schema.len() <= 32768 && !desc.automatic_retry);
        let schema: Value = serde_json::from_str(&desc.config_schema).unwrap();
        assert!(!desc.config_schema.contains("siteOrigin"));
        let mut form = schema.clone();
        if desc.kind == KIND {
            let routes = form.as_object_mut().unwrap().remove("lookups").unwrap();
            assert_eq!(routes.as_object().unwrap().len(), 8);
            for (name, route) in routes.as_object().unwrap() {
                form = forms::with_lookup(form, name, route.clone()).unwrap();
            }
            assert_eq!(form["fields"][0]["default"], "posts");
            assert_eq!(form["fields"][1]["default"], "find");
            assert_eq!(form["fields"][1]["options"].as_array().unwrap().len(), 17);
        } else {
            assert_eq!(desc.kind, UPLOAD);
            assert_eq!(form["uploadFormats"], json!(["form-data"]));
        }
        assert_eq!(forms::schema(form).unwrap(), schema);
    }
    for &(op, _, resource, _) in operations::ACTIONS {
        for r in ["posts", "pages", "users", "categories", "tags", "media"] {
            let config = json!({"resource":r,"credential":{},"postId":"7","pageId":"7","mediaId":"7","userId":"7"});
            assert_eq!(Plan::new(op, &config, 1).is_ok(), resource.path() == r);
        }
    }
    assert!(Plan::new("findPages", &json!({}), 1).is_err());
    assert!(
        Plan::new(
            "find",
            &json!({"$expressions":{"includeMetadata":"true"}}),
            1
        )
        .is_err()
    );
}

fn media() -> Value {
    json!({"id":7,"title":{"rendered":"<b>Cover</b>"},"alt_text":"Sky","mime_type":"image/png","source_url":"https://cdn.example.org/file.png","private":"hidden"})
}

#[test]
fn media_projection_rejects_bad_urls_and_wrong_ids() {
    let project = |row| operations::Resource::Media.project(row, false, Some(7), false);
    let mut row = media();
    let item = project(row.clone()).unwrap();
    assert_eq!(item["title"], "Cover");
    assert_eq!(item.as_object().unwrap().len(), 5);
    row["id"] = json!(8);
    assert!(project(row).is_err());
    for url in [
        "data:text/plain,x",
        "https://u:p@cdn.example.org",
        "not a URL",
    ] {
        let mut row = media();
        row["source_url"] = json!(url);
        assert!(project(row).is_err());
    }
}

#[test]
fn filtered_pages_keep_criteria_and_project_only_editorial_fields() {
    let config = json!({"modifiedAfter":"expr","modifiedBefore":"expr","includeMetadata":true,"pagination":"all"});
    host::VALUES.set(json!({"modifiedAfter":"2026-01-03T12:00:00+01:00","modifiedBefore":"2026-01-03T11:02:00Z"}));
    let mut row = post(3);
    let extra = json!({"modified":"2026-01-03T12:01:00","modified_gmt":"2026-01-03T11:01:00","author":1,"featured_media":0,"slug":"draft","status":"publish","tags":[],"categories":[1]});
    row.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let two = || vec![reply(json!([row]), Some(2)), reply(json!([row]), Some(2))];
    let result = items(&run(config.clone(), two()));
    assert_eq!(result.len(), 2);
    assert_eq!(result[0], result[1]);
    assert_eq!(result[0].1["title"], "T");
    assert_eq!(result[0].1["categories"], json!([1]));
    assert!(result[0].1.get("password").is_none());
    for url in host::URLS.take() {
        let parsed = Url::parse(&url).unwrap();
        let q = parsed
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(q["modified_after"], "2026-01-03T12:00:00+01:00");
        assert_eq!(q["modified_before"], "2026-01-03T11:02:00Z");
        assert_eq!(q["orderby"], "modified");
        assert_eq!(q["order"], "asc");
        assert!(q["_fields"].ends_with("categories,tags"));
    }
    let mut bad = row.clone();
    bad["tags"] = json!([0]);
    let outputs = run(
        config,
        vec![reply(json!([row]), Some(2)), reply(json!([bad]), Some(2))],
    );
    assert!(matches!(outputs.as_slice(), [Outcome::Failure(_)]));
}

#[test]
fn invalid_or_ambiguous_time_ranges_never_dispatch() {
    for after in [
        "2026-02-29T12:00:00Z",
        "2026-01-03",
        "2026-01-03T11:00:00",
        "2026-01-03T13:00:00+01:00",
        "2026-01-03T13:00:00Z",
    ] {
        let config = json!({"modifiedAfter":after,"modifiedBefore":"2026-01-03T12:00:00Z"});
        host::VALUES.set(config.clone());
        assert!(matches!(
            run(config, vec![]).as_slice(),
            [Outcome::Failure(_)]
        ));
    }
}

fn upload(rows: Vec<Value>, collect: bool) -> Result<Vec<Outcome>, NodeError> {
    let result = WordPress::execute(
        UPLOAD.into(),
        Context {
            config: json!({"credential":{"type":"bearer","url":"https://example.org:9443/blog"}})
                .to_string(),
            inputs: vec![PortItems {
                port: "main".into(),
                items: json!(rows).to_string(),
            }],
            batch: None,
            resumed: false,
            collect_item_errors: collect,
            node_id: "upload".into(),
            run_id: "test".into(),
        },
    )?;
    let NodeResult::Output(out) = result else {
        panic!()
    };
    Ok(out)
}

fn file(index: u128) -> Value {
    json!({"binary":{"id":uuid::Uuid::from_u128(index+1).to_string()}})
}

#[test]
fn preflight_all_files_before_sending() {
    for name in [
        ".",
        "..",
        "",
        "a/b",
        "a\\b",
        "x\"y",
        "newline\n",
        "   ",
        &"é".repeat(128),
    ] {
        host::VALUES.set(json!({"filename":name,"contentType":"image/png"}));
        assert!(upload(vec![file(0)], true).is_err());
    }
    for mime in [
        "*/*",
        "image/*",
        "image/png\r\n",
        "image",
        "image/png,foo",
        "multipart/form-data; boundary=a",
    ] {
        host::VALUES.set(json!({"filename":"été.png","contentType":mime}));
        assert!(upload(vec![file(0)], true).is_err());
    }
    host::VALUES.set(json!({"filename":"été.png","contentType":"image/png"}));
    assert!(upload(vec![file(0), json!({"binary":{"id":"foreign"}})], true).is_err());
    assert!(upload((0..17).map(file).collect(), false).is_err());
}

#[test]
fn oversized_second_file_blocks_the_whole_upload_before_dispatch() {
    host::VALUES.set(json!({"filename":"été.png","contentType":"image/png"}));
    let mut first = file(0);
    first["binary"]["size"] = json!(5_000_000);
    let mut second = file(1);
    second["binary"]["size"] = json!(5_000_001);
    assert!(matches!(upload(vec![first.clone(),second],true),
        Err(NodeError::Config(e)) if e.contains("item 1") && e.contains("5,000,000")));
    let mut receipt = reply(media(), None);
    receipt.status = 201;
    host::REPLIES.set([receipt].into());
    assert_eq!(items(&upload(vec![first], false).unwrap()).len(), 1);
}

#[test]
fn upload_origins_and_failure_policy() {
    host::VALUES.set(json!({"filename":"été.png","contentType":"image/png"}));
    for collect in [false, true] {
        let replies = (0..if collect { 16 } else { 2 })
            .map(|i| {
                let mut r = reply(media(), None);
                r.status = if i == 1 { 200 } else { 201 };
                r
            })
            .collect();
        host::REPLIES.set(replies);
        let out = upload((0..16).map(file).collect(), collect).unwrap();
        assert_eq!(out.len(), if collect { 16 } else { 2 });
        assert!(host::REPLIES.take().is_empty());
        let Outcome::Failure(error) = &out[1] else {
            panic!()
        };
        assert_eq!(error.origin.index, 1);
        assert!(error.message.contains(operations::UNCERTAIN));
        if collect {
            assert_eq!(items(&out[15..])[0].0, 15);
        }
    }
}

#[test]
fn only_all_pages_reserves_a_hundred_requests() {
    for (name, resource) in [
        ("find", "posts"),
        ("findPages", "pages"),
        ("findUsers", "users"),
        ("findMedia", "media"),
    ] {
        let all = json!({"resource":resource,"pagination":"all"});
        assert!(Plan::new(name, &all, 10).is_ok());
        assert!(Plan::new(name, &all, 11).is_err());
        assert!(Plan::new(name, &json!({"resource":resource}), 1024).is_ok());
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
