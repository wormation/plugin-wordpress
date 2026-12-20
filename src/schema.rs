use serde_json::{Value, json};

pub(super) fn fields() -> Value {
    let lists = [
        "find",
        "findPages",
        "findUsers",
        "findCategories",
        "findTags",
    ];
    let documents = ["createPost", "updatePost", "createPage", "updatePage"];
    let users = ["createUser", "updateUser"];
    let options = [
        ("find", "Posts · Get all posts"),
        ("get", "Posts · Get post"),
        ("createPost", "Posts · Create post"),
        ("updatePost", "Posts · Update post"),
        ("findPages", "Pages · Get all pages"),
        ("getPage", "Pages · Get page"),
        ("createPage", "Pages · Create page"),
        ("updatePage", "Pages · Update page"),
        ("findUsers", "Users · Get all users"),
        ("getUser", "Users · Get user"),
        ("createUser", "Users · Create user"),
        ("updateUser", "Users · Update user"),
        ("findCategories", "Terms · Find categories"),
        ("findTags", "Terms · Find tags"),
    ]
    .map(|(value, label)| json!({"value":value,"label":label}));
    let mut fields = vec![
        json!({"name":"operation","label":"Operation","type":"select","default":"find","options":options}),
        json!({"name":"siteOrigin","label":"HTTPS site URL","type":"string","required":true,"placeholder":"https://example.org/blog"}),
        json!({"name":"search","label":"Search","type":"string","expression":true,"showIf":{"operation":lists}}),
        json!({"name":"pagination","label":"Pagination","type":"select","default":"one","options":[{"value":"one","label":"One page"},{"value":"all","label":"All pages"}],"showIf":{"operation":["find","findPages","findUsers"]}}),
        json!({"name":"page","label":"Page","type":"string","expression":true,"default":"1","showIf":{"operation":lists,"pagination":["one"]}}),
        json!({"name":"pageSize","label":"Page size (1–25)","type":"number","default":10,"showIf":{"operation":lists}}),
        json!({"name":"groupedPage","label":"Grouped page","type":"boolean","widget":"checkbox",
            "default":false,"showIf":{"operation":lists},
            "description":"Return the resource array and nextPage in one item per input. Leave unchecked for one item per record."}),
    ];
    for (name, label, ops) in [
        ("postId", "Post ID", ["get", "updatePost"]),
        ("pageId", "Page ID", ["getPage", "updatePage"]),
        ("userId", "User ID", ["getUser", "updateUser"]),
    ] {
        fields.push(json!({"name":name,"label":label,"type":"string","required":true,"expression":true,"showIf":{"operation":ops}}));
    }
    for (name, label, kind) in [
        ("title", "Title", "string"),
        ("content", "Content (text or HTML)", "text"),
        ("slug", "Slug", "string"),
    ] {
        fields.push(json!({"name":name,"label":label,"type":kind,"expression":true,"showIf":{"operation":documents}}));
    }
    for (name, label) in [
        ("categoryIds", "Category IDs (JSON array)"),
        ("tagIds", "Tag IDs (JSON array)"),
    ] {
        fields.push(json!({"name":name,"label":label,"type":"string","placeholder":"[12, 34]","expression":true,"showIf":{"operation":["createPost","updatePost"]}}));
    }
    fields.push(json!({"name":"status","label":"Status","type":"select","default":"default","showIf":{"operation":documents},"options":[
        {"value":"default","label":"Draft on create · Keep current status on update"},
        {"value":"draft","label":"Draft"},{"value":"pending","label":"Pending"},{"value":"private","label":"Private"},{"value":"publish","label":"Publish"}
    ]}));
    fields.push(json!({"name":"username","label":"Username","type":"string","required":true,"expression":true,"showIf":{"operation":["createUser"]}}));
    for (name, label) in [
        ("email", "Email (required on create)"),
        ("name", "Display name"),
        ("firstName", "First name"),
        ("lastName", "Last name"),
        ("description", "Description"),
        ("url", "Website URL"),
    ] {
        fields.push(json!({"name":name,"label":label,"type":if name=="description"{"text"}else{"string"},"expression":true,"showIf":{"operation":users}}));
    }
    fields.push(json!({"name":"role","type":"select","label":"Role (replaces existing roles)","default":"default","showIf":{"operation":users},"options":[
        {"value":"default","label":"Subscriber on create · Keep current roles on update"},
        {"value":"subscriber","label":"Subscriber"},{"value":"contributor","label":"Contributor"},{"value":"author","label":"Author"},{"value":"editor","label":"Editor"}
    ]}));
    for field in &mut fields {
        if field["expression"] != true {
            field["runtimeExpression"] = json!(false);
        }
    }
    json!({"fields":fields,"pagedReads":true,"pageLimit":100,"randomHex":true})
}
