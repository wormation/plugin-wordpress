use serde_json::{Value, json};
use wormation_plugin_sdk::forms::{Field, dependent_option, option};

pub(super) fn upload() -> Value {
    json!({"uploadFormats":["form-data"],"fields":[
        {"name":"filename","label":"Filename","type":"string","expression":true,"required":true,
         "default":"{{ $json.filename }}","placeholder":"cover.jpg",
         "description":"Requires binary.id from this run. Files may be public even for a draft."},
        {"name":"contentType","label":"MIME type","type":"string","expression":true,"required":true,
         "default":"{{ $json.contentType }}","placeholder":"image/jpeg"}
    ]})
}

fn lookups() -> Value {
    let mut routes = json!({});
    for (field, collection) in [
        ("postId", "posts"),
        ("pageId", "pages"),
        ("authorId", "users"),
        ("userId", "users"),
        ("categoryId", "categories"),
        ("tagId", "tags"),
        ("mediaId", "media"),
        ("featuredMediaId", "media"),
    ] {
        let titled = matches!(collection, "posts" | "pages" | "media");
        let mut query =
            json!({"_fields":{"value":if titled {"id,title,slug"} else {"id,name,slug"}}});
        if matches!(collection, "posts" | "pages") {
            query["status"] = json!({"field":"lookupStatus"});
        }
        if field == "featuredMediaId" {
            query["media_type"] = json!({"value":"image"});
        }
        routes[field] = json!({
            "path":format!("/wp-json/wp/v2/{collection}"),"items":"","query":query,
            "search":"search","page":{"param":"page","size":"per_page"},
            "label":[if titled {"/title/rendered"} else {"/name"},"/slug"],
            "detail":"/slug","value":"/id"
        });
    }
    routes
}

pub(super) fn fields() -> Value {
    let lists = [
        "find",
        "findPages",
        "findUsers",
        "findCategories",
        "findTags",
        "findMedia",
    ];
    let documents = ["createPost", "updatePost", "createPage", "updatePage"];
    let users = ["createUser", "updateUser"];
    let resources = [
        ("posts", "Posts"),
        ("pages", "Pages"),
        ("users", "Users"),
        ("categories", "Categories"),
        ("tags", "Tags"),
        ("media", "Media"),
    ];
    let options = super::operations::ACTIONS
        .iter()
        .map(|(id, label, resource, _)| dependent_option(id, label, &[resource.path()], &[]))
        .collect();
    let mut fields = vec![
        Field::resource(resources.map(|(v, l)| option(v, l)).to_vec())
            .required(true)
            .searchable()
            .default_value("posts")
            .render(),
        Field::operation(options)
            .required(true)
            .depends_on("resource")
            .searchable()
            .default_value("find")
            .render(),
        json!({"name":"lookupStatus","label":"Look up status","type":"select","default":"publish",
            "showIf":{"operation":["get","updatePost","getPage","updatePage"]},
            "description":"Filters the picker only. Does not change publication status.",
            "options":[option("publish","Published"),option("draft","Draft"),option("pending","Pending"),option("private","Private")]}),
    ];
    for (name, label, ops) in [
        ("postId", "Post ID", ["get", "updatePost"]),
        ("pageId", "Page ID", ["getPage", "updatePage"]),
        ("userId", "User ID", ["getUser", "updateUser"]),
        ("mediaId", "Media ID", ["getMedia", "updateMedia"]),
    ] {
        fields.push(json!({"name":name,"label":label,"type":"string","required":true,"expression":true,"showIf":{"operation":ops}}));
    }
    for (name, label, kind) in [
        ("content", "Content (text or HTML)", "text"),
        ("slug", "Slug", "string"),
        ("authorId", "Author ID", "string"),
        ("featuredMediaId", "Featured image ID", "string"),
    ] {
        fields.push(json!({"name":name,"label":label,"type":kind,"expression":true,"showIf":{"operation":documents}}));
    }
    fields.push(json!({"name":"title","label":"Title","type":"string","expression":true,
        "showIf":{"operation":["createPost","updatePost","createPage","updatePage","updateMedia"]}}));
    for (name, label) in [("altText", "Alt text"), ("caption", "Caption")] {
        fields.push(json!({"name":name,"label":label,"type":"text","expression":true,"showIf":{"operation":["updateMedia"]}}));
    }
    for (prefix, label) in [("category", "Category"), ("tag", "Tag")] {
        let mode = format!("{prefix}Mode");
        let posts = ["createPost", "updatePost"];
        fields.push(json!({"name":mode,"label":format!("{label} assignment"),"type":"select","default":"array",
            "showIf":{"operation":posts},"options":[option("array","ID array"),option("single","Single ID")],
            "description":"Replaces the entire set. Leave blank to omit, or use [] to clear subject to site defaults."}));
        fields.push(json!({"name":format!("{prefix}Id"),"label":format!("{label} ID"),"type":"string","expression":true,
            "showIf":{"operation":posts,(mode.clone()):["single"]}}));
        fields.push(json!({"name":format!("{prefix}Ids"),"label":format!("{label} IDs (JSON array)"),"type":"string","placeholder":"[12, 34]","expression":true,"showIf":{"operation":posts,(mode):["array"]}}));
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
    fields.push(json!({"name":"search","label":"Search","type":"string","expression":true,"showIf":{"operation":lists}}));
    for (name, label) in [
        ("modifiedAfter", "Modified after"),
        ("modifiedBefore", "Modified before"),
    ] {
        fields.push(json!({"name":name,"label":label,"type":"string","expression":true,
            "showIf":{"operation":["find","findPages"]},"placeholder":"2026-12-01T00:00:00",
            "description":"Exclusive ISO 8601 bound. Use the site timezone and overlap successive windows."}));
    }
    fields.extend([
        json!({"name":"includeMetadata","label":"Include editorial metadata","type":"boolean","widget":"checkbox","default":false,
            "showIf":{"operation":["find","findPages","get","getPage"]}}),
        json!({"name":"pagination","label":"Pagination","type":"select","default":"one","options":[{"value":"one","label":"One page"},{"value":"all","label":"All pages"}],"showIf":{"operation":["find","findPages","findUsers","findMedia"]}}),
        json!({"name":"page","label":"Page (one page only)","type":"string","expression":true,"default":"1","showIf":{"operation":lists}}),
        json!({"name":"pageSize","label":"Page size (1–25)","type":"number","default":10,"showIf":{"operation":lists}}),
        json!({"name":"groupedPage","label":"Grouped page","type":"boolean","widget":"checkbox",
            "default":false,"showIf":{"operation":lists},
            "description":"Return the resource array and nextPage in one item per input. Leave unchecked for one item per record."}),
    ]);
    for field in &mut fields {
        if field["expression"] != true {
            field["runtimeExpression"] = json!(false);
        }
    }
    // Validate the identical declarations with forms::with_lookup in native tests;
    // repeated whole-form validation would consume descriptor fuel in the guest.
    json!({"fields":fields,"lookups":lookups(),"pagedReads":true,"pageLimit":100,"randomHex":true})
}
