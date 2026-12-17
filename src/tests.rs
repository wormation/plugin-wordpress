use super::*;
use operations::Plan;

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
