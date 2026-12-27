use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Resource {
    Posts,
    Pages,
    Users,
    Categories,
    Tags,
    Media,
}
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    List,
    Get,
    Create,
    Update,
}

pub(super) const ACTIONS: &[(&str, &str, Resource, Action)] = {
    use Action::*;
    use Resource::*;
    &[
        ("find", "Get all posts", Posts, List),
        ("get", "Get post", Posts, Get),
        ("createPost", "Create post", Posts, Create),
        ("updatePost", "Update post", Posts, Update),
        ("findPages", "Get all pages", Pages, List),
        ("getPage", "Get page", Pages, Get),
        ("createPage", "Create page", Pages, Create),
        ("updatePage", "Update page", Pages, Update),
        ("findUsers", "Get all users", Users, List),
        ("getUser", "Get user", Users, Get),
        ("createUser", "Create user", Users, Create),
        ("updateUser", "Update user", Users, Update),
        ("findCategories", "Find categories", Categories, List),
        ("findTags", "Find tags", Tags, List),
        ("findMedia", "Find media", Media, List),
        ("getMedia", "Get media", Media, Get),
        ("updateMedia", "Update media", Media, Update),
    ]
};
pub(super) const MEDIA_FIELDS: &str = "id,title,alt_text,mime_type,source_url";

pub(super) struct Plan<'a> {
    name: &'a str,
    config: &'a Value,
    resource: Resource,
    action: Action,
    all: bool,
    grouped: bool,
    metadata: bool,
    size: u64,
}

const LARGE: &str =
    "collection exceeds limits; choose One page with Grouped page and follow nextPage";
pub(super) const UNCERTAIN: &str = "write may have succeeded; check WordPress before retrying";
const INVALID: &str = "invalid WordPress response";

impl Resource {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Posts => "posts",
            Self::Pages => "pages",
            Self::Users => "users",
            Self::Categories => "categories",
            Self::Tags => "tags",
            Self::Media => "media",
        }
    }
    fn fields(self, write: bool, metadata: bool) -> &'static str {
        match self {
            Self::Users => "id,name,slug,link",
            Self::Categories | Self::Tags => "id,name,slug",
            Self::Media => MEDIA_FIELDS,
            _ if write => "id,link,status,slug",
            Self::Posts if metadata => {
                "id,link,title,content,slug,status,modified,modified_gmt,author,featured_media,categories,tags"
            }
            Self::Pages if metadata => {
                "id,link,title,content,slug,status,modified,modified_gmt,author,featured_media"
            }
            _ => "id,link,title,content",
        }
    }
    pub(super) fn project(
        self,
        row: Value,
        write: bool,
        expected: Option<u64>,
        metadata: bool,
    ) -> Result<Value, String> {
        let id = row["id"]
            .as_u64()
            .filter(|v| *v > 0 && expected.is_none_or(|e| e == *v))
            .ok_or(INVALID)?;
        let string = |key: &str| row[key].as_str().ok_or(INVALID);
        if self == Self::Media {
            let source = string("source_url")?;
            let url = Url::parse(source).map_err(|_| INVALID)?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
                || source.contains(char::is_control)
                || !concrete_mime(string("mime_type")?)
            {
                return Err(INVALID.into());
            }
            return Ok(
                json!({"id":id,"title":plain_text(row["title"]["rendered"].as_str().ok_or(INVALID)?),
                "alt_text":string("alt_text")?,"mime_type":string("mime_type")?,"source_url":source}),
            );
        }
        if matches!(self, Self::Categories | Self::Tags) {
            return Ok(json!({"id":id,"name":plain_text(string("name")?),"slug":string("slug")?}));
        }
        if !write && self != Self::Users {
            let mut extra = json!({});
            if metadata {
                for key in ["slug", "status", "modified", "modified_gmt"] {
                    let value = string(key)?;
                    if key.starts_with("modified") && timestamp(value).is_err()
                        || key == "status" && value.trim().is_empty()
                    {
                        return Err(INVALID.into());
                    }
                    extra[key] = json!(value);
                }
                for key in ["author", "featured_media"] {
                    extra[key] = json!(row[key].as_u64().ok_or(INVALID)?);
                }
                if self == Self::Posts {
                    for key in ["categories", "tags"] {
                        if !row[key].as_array().is_some_and(|ids| {
                            ids.iter().all(|id| id.as_u64().is_some_and(|n| n > 0))
                        }) {
                            return Err(INVALID.into());
                        }
                        extra[key] = row[key].clone();
                    }
                }
            }
            let mut item = serde_json::from_value::<Post>(row)
                .map_err(|_| INVALID)?
                .into_item()?;
            item.as_object_mut()
                .unwrap()
                .append(extra.as_object_mut().unwrap());
            return Ok(item);
        }
        let link = string("link")?;
        let url = Url::parse(link).map_err(|_| INVALID)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(INVALID.into());
        }
        let mut result = json!({"id":id,"slug":string("slug")?,"link":link});
        if self == Self::Users {
            result["name"] = json!(plain_text(string("name")?));
        } else {
            let status = string("status")?;
            if status.trim().is_empty() {
                return Err(INVALID.into());
            }
            result["status"] = json!(status);
        }
        Ok(result)
    }
}

fn setting<'a>(config: &'a Value, key: &str, default: &'a str) -> Result<&'a str, String> {
    literal(config, key)?;
    config.get(key).map_or(Ok(default), |v| {
        v.as_str().ok_or_else(|| format!("invalid {key}"))
    })
}

fn flag(config: &Value, key: &str) -> Result<bool, String> {
    literal(config, key)?;
    config
        .get(key)
        .map_or(Some(false), Value::as_bool)
        .ok_or_else(|| format!("{key} must be a boolean"))
}

// WordPress accepts a local date-time or a timestamp with an explicit offset.
// Comparing a mixture of the two would require guessing the site's timezone.
fn timestamp(value: &str) -> Result<(bool, chrono::NaiveDateTime), String> {
    let invalid = "Use an ISO 8601 date-time such as 2026-01-31T12:00:00";
    if value.len() < 19
        || !value
            .bytes()
            .zip(b"0000-00-00T00:00:00")
            .all(|(byte, expected)| {
                if *expected == b'0' {
                    byte.is_ascii_digit()
                } else {
                    byte == *expected
                }
            })
    {
        return Err(invalid.into());
    }
    if let Ok(date) = chrono::DateTime::parse_from_rfc3339(value) {
        return Ok((true, date.naive_utc()));
    }
    chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .map(|date| (false, date))
        .map_err(|_| invalid.into())
}

impl<'a> Plan<'a> {
    pub(super) fn new(name: &'a str, config: &'a Value, total: u32) -> Result<Self, String> {
        use Action::*;
        use Resource::*;
        literal(config, "operation")?;
        let &(_, _, resource, action) = ACTIONS
            .iter()
            .find(|entry| entry.0 == name)
            .ok_or("select a WordPress operation")?;
        if setting(config, "resource", "posts")? != resource.path() {
            return Err("select a valid operation for this resource".into());
        }
        let mut plan = Self {
            name,
            config,
            resource,
            action,
            all: false,
            grouped: false,
            metadata: matches!(resource, Posts | Pages)
                && matches!(action, List | Get)
                && flag(config, "includeMetadata")?,
            size: 10,
        };
        if action == List {
            plan.grouped = flag(config, "groupedPage")?;
            literal(config, "pageSize")?;
            if !matches!(resource, Tags | Categories) {
                plan.all = match setting(config, "pagination", "one")? {
                    "one" => false,
                    "all" => true,
                    _ => return Err("choose One page or All pages".into()),
                };
            }
            if let Some(size) = config.get("pageSize") {
                plan.size = size
                    .as_u64()
                    .filter(|v| (1..=25).contains(v))
                    .ok_or("page size must be an integer from 1 to 25")?;
            }
        }
        if matches!(action, Get | Update)
            && config[plan.id_key()]
                .as_str()
                .is_none_or(|s| s.trim().is_empty())
        {
            return Err(format!("enter {}", plan.id_key()));
        }
        if plan.all && total > 10 {
            return Err("Split All pages into batches of at most ten inputs".into());
        }
        if plan.write() {
            if !config["credential"].is_object() {
                return Err("select a WordPress credential for writes".into());
            }
            if resource == Users {
                if !matches!(
                    setting(config, "role", "default")?,
                    "default" | "subscriber" | "contributor" | "author" | "editor"
                ) {
                    return Err("unsupported WordPress role".into());
                }
            } else if resource != Media
                && !matches!(
                    setting(config, "status", "default")?,
                    "default" | "draft" | "pending" | "private" | "publish"
                )
            {
                return Err("unsupported WordPress status".into());
            }
        }
        Ok(plan)
    }
    pub(super) fn write(&self) -> bool {
        matches!(self.action, Action::Create | Action::Update)
    }
    fn id_key(&self) -> &'static str {
        match self.resource {
            Resource::Users => "userId",
            Resource::Pages => "pageId",
            Resource::Media => "mediaId",
            _ => "postId",
        }
    }

    fn text(&self, key: &str, scope: &Source) -> Result<String, String> {
        if self.config.get(key).is_none() {
            return Ok(String::new());
        }
        match render(key, scope) {
            Ok(Value::String(s)) => Ok(s),
            _ => Err(format!("{key} must resolve to text")),
        }
    }

    fn optional_id(&self, key: &str, scope: &Source) -> Result<Option<u64>, String> {
        if self.config.get(key).is_none() {
            return Ok(None);
        }
        let value = render(key, scope)?;
        if value.is_null() || value.as_str().is_some_and(|s| s.trim().is_empty()) {
            return Ok(None);
        }
        positive_id(key, &value).map(Some)
    }

    fn body(&self, scope: &Source) -> Result<Value, String> {
        let mut body = json!({});
        let create = self.action == Action::Create;
        if self.resource == Resource::Media {
            for (key, field) in [
                ("title", "title"),
                ("altText", "alt_text"),
                ("caption", "caption"),
            ] {
                let value = self.text(key, scope)?;
                if !value.trim().is_empty() {
                    body[field] = json!(value);
                }
            }
        } else if self.resource == Resource::Users {
            for (key, field) in [
                ("username", "username"),
                ("email", "email"),
                ("name", "name"),
                ("firstName", "first_name"),
                ("lastName", "last_name"),
                ("description", "description"),
                ("url", "url"),
            ] {
                if key == "username" && !create {
                    continue;
                }
                let value = self.text(key, scope)?;
                if !value.trim().is_empty() {
                    body[field] = Value::String(value);
                }
            }
            if create && (body["username"].is_null() || body["email"].is_null()) {
                return Err("enter a username and email".into());
            }
            let role = setting(self.config, "role", "default")?;
            if create || role != "default" {
                body["roles"] = json!([if role == "default" {
                    "subscriber"
                } else {
                    role
                }]);
            }
            if create {
                // Two independent v4 UUIDs provide 244 random bits.
                body["password"] = render("$randomHex", scope)?;
            }
        } else {
            for key in ["title", "content", "slug"] {
                let value = self.text(key, scope)?;
                if !value.trim().is_empty() {
                    body[key] = Value::String(value);
                }
            }
            if create && body["title"].is_null() && body["content"].is_null() {
                return Err("enter a title or content".into());
            }
            let status = setting(self.config, "status", "default")?;
            if create || status != "default" {
                body["status"] = json!(if status == "default" { "draft" } else { status });
            }
            for (key, field) in [
                ("authorId", "author"),
                ("featuredMediaId", "featured_media"),
            ] {
                if let Some(id) = self.optional_id(key, scope)? {
                    body[field] = json!(id);
                }
            }
            if self.resource == Resource::Posts {
                for (mode, single, key, field) in [
                    ("categoryMode", "categoryId", "categoryIds", "categories"),
                    ("tagMode", "tagId", "tagIds", "tags"),
                ] {
                    match setting(self.config, mode, "array")? {
                        "single" => {
                            if let Some(id) = self.optional_id(single, scope)? {
                                body[field] = json!([id]);
                            }
                            continue;
                        }
                        "array" => (),
                        _ => return Err(format!("invalid {mode}")),
                    }
                    let Some(raw) = self.config.get(key) else {
                        continue;
                    };
                    if raw.is_null() {
                        continue;
                    }
                    let ids = match render(key, scope)? {
                        Value::String(s) if s.trim().is_empty() => continue,
                        Value::String(s) => {
                            serde_json::from_str(&s).map_err(|_| format!("invalid {key}"))?
                        }
                        ids => ids,
                    };
                    if !ids.as_array().is_some_and(|a| {
                        a.len() <= 100 && a.iter().all(|id| id.as_u64().is_some_and(|v| v > 0))
                    }) {
                        return Err(format!("{key} needs up to 100 positive integers"));
                    }
                    body[field] = ids;
                }
            }
        }
        if body == json!({}) {
            return Err("provide at least one change".into());
        }
        Ok(body)
    }

    pub(super) fn request(&self, origin: &Url, scope: &Source) -> Result<Vec<String>, String> {
        let write = self.write();
        let mut url = origin.clone();
        let path = format!(
            "{}/wp-json/wp/v2/{}",
            origin.path().trim_end_matches('/'),
            self.resource.path()
        );
        let mut expected = None;
        if matches!(self.action, Action::Get | Action::Update) {
            let key = self.id_key();
            let id = positive(key, scope)?;
            url.set_path(&format!("{path}/{id}"));
            expected = Some(id);
        } else {
            url.set_path(&path);
        }
        url.query_pairs_mut()
            .append_pair("_fields", self.resource.fields(write, self.metadata));
        if self.action == Action::List {
            return self.list(url, scope);
        }
        let mut password = None;
        let payload = if write {
            let body = self.body(scope)?;
            password = body["password"].as_str().map(str::to_owned);
            let bytes = serde_json::to_vec(&body).map_err(|_| "invalid WordPress write")?;
            if bytes.len() > MAX_REPLY_BYTES {
                return Err("write exceeds 2 MiB".into());
            }
            Some(bytes)
        } else {
            None
        };
        let (body, _, status) = send(url, payload)?;
        let result = self
            .resource
            .project(body, write, expected, self.metadata)
            .map_err(|e| {
                if write {
                    format!("{e} (HTTP {status}); {UNCERTAIN}")
                } else {
                    e
                }
            })?;
        let item = result.to_string();
        if password.is_some_and(|secret| item.contains(&secret)) {
            return Err(UNCERTAIN.into());
        }
        Ok(vec![item])
    }

    fn list(&self, mut url: Url, scope: &Source) -> Result<Vec<String>, String> {
        let search = self.text("search", scope)?;
        if search.len() > 1024 {
            return Err("search exceeds 1024 bytes".into());
        }
        let legacy = self.name == "find" && !self.all;
        let mut page = if self.all {
            1
        } else {
            positive("page", scope)?
        };
        if legacy {
            url.query_pairs_mut().append_pair("page", &page.to_string());
        }
        url.query_pairs_mut()
            .append_pair("per_page", &self.size.to_string());
        if !search.trim().is_empty() {
            url.query_pairs_mut().append_pair("search", search.trim());
        }
        if matches!(self.resource, Resource::Posts | Resource::Pages) {
            let mut after = None;
            let mut filtered = false;
            for (key, param) in [
                ("modifiedAfter", "modified_after"),
                ("modifiedBefore", "modified_before"),
            ] {
                let text = self.text(key, scope)?;
                let value = text.trim();
                if value.is_empty() {
                    continue;
                }
                let (zoned, date) = timestamp(value)?;
                if let Some((prior_zone, prior)) = after
                    && (prior_zone != zoned || prior >= date)
                {
                    return Err(
                        "Use ordered modification bounds, both local or both with offsets".into(),
                    );
                }
                after = Some((zoned, date));
                filtered = true;
                url.query_pairs_mut().append_pair(param, value);
            }
            if filtered {
                url.query_pairs_mut()
                    .append_pair("orderby", "modified")
                    .append_pair("order", "asc");
            }
        }
        // Stage this input until every page has been validated. Keep the
        // original grouped projection's byte ceiling in both output modes.
        let mut rows = Vec::new();
        let mut previous_total = None;
        let mut bytes = json!({(self.resource.path()):[],"nextPage":null})
            .to_string()
            .len();
        loop {
            let mut request = url.clone();
            if !legacy {
                request
                    .query_pairs_mut()
                    .append_pair("page", &page.to_string());
            }
            let (body, headers, _) = send(request, None)?;
            let total = page_count(&headers)?;
            let Value::Array(values) = body else {
                return Err(INVALID.into());
            };
            if values.len() as u64 > self.size {
                return Err("more records than requested".into());
            }
            if let Some(last) = total {
                if self.all && (last > 100 || rows.len() + values.len() > 1000) {
                    return Err(LARGE.into());
                }
                let empty = last == 0 && page == 1 && values.is_empty();
                if previous_total.is_some_and(|prior| prior != last)
                    || (!empty && (last < page || values.is_empty()))
                {
                    return Err("inconsistent X-WP-TotalPages".into());
                }
                previous_total = total;
            } else if self.all {
                return Err("missing X-WP-TotalPages".into());
            }
            for value in values {
                // Keep only the final JSON, not a tree for every previous page.
                let row = self
                    .resource
                    .project(value, false, None, self.metadata)?
                    .to_string();
                if self.all {
                    bytes += row.len() + usize::from(!rows.is_empty());
                    if bytes > MAX_REPLY_BYTES {
                        return Err(LARGE.into());
                    }
                }
                rows.push(row);
            }
            let next = total.filter(|last| page < *last).map(|_| page + 1);
            if !self.all || next.is_none() {
                if self.grouped {
                    // The key is a fixed resource name; every row is already
                    // JSON-encoded. Preserve escaped content without reparsing.
                    let mut group = String::with_capacity(bytes);
                    group.push_str(&format!(r#"{{"{}":["#, self.resource.path()));
                    for (i, row) in rows.into_iter().enumerate() {
                        if i != 0 {
                            group.push(',');
                        }
                        group.push_str(&row);
                    }
                    group.push_str(&format!(r#"],"nextPage":{}}}"#, json!(next)));
                    return Ok(vec![group]);
                }
                return Ok(rows);
            }
            if rows.len() >= 1000 {
                return Err(LARGE.into());
            }
            page += 1;
        }
    }
}

fn page_count(headers: &[(String, String)]) -> Result<Option<u64>, String> {
    let mut total = None;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("x-wp-totalpages") {
            if total.is_some() {
                return Err("duplicate X-WP-TotalPages".into());
            }
            total = Some(value.parse().map_err(|_| "invalid X-WP-TotalPages")?);
        }
    }
    Ok(total)
}

type Headers = Vec<(String, String)>;

fn send(url: Url, body: Option<Vec<u8>>) -> Result<(Value, Headers, u16), String> {
    let write = body.is_some();
    let reply = host::http_fetch(&host::HttpRequest {
        url: url.into(),
        method: if write { "POST" } else { "GET" }.into(),
        headers: if write {
            vec![("content-type".into(), "application/json".into())]
        } else {
            vec![]
        },
        body,
        timeout_ms: if write { WRITE_TIMEOUT_MS } else { 30_000 },
        max_response_bytes: MAX_REPLY_BYTES as u32,
    })
    .map_err(|_| {
        if write {
            UNCERTAIN
        } else {
            "request failed; check the site, access and worker limits"
        }
    })?;
    if !(200..300).contains(&reply.status) {
        return Err(status_error(&reply, write));
    }
    let value = serde_json::from_slice(&reply.body).map_err(|_| {
        let message = if write { UNCERTAIN } else { INVALID };
        format!("{message} (HTTP {})", reply.status)
    })?;
    Ok((value, reply.headers, reply.status))
}

// A proxy or security plugin can deny a request before WordPress checks the
// account. Only return fixed messages, never remote text, codes or headers.
fn forbidden(reply: &host::HttpResponse) -> &'static str {
    let html = reply.headers.iter().any(|(key, value)| {
        key.eq_ignore_ascii_case("content-type")
            && value
                .split(';')
                .next()
                .is_some_and(|ty| ty.trim().eq_ignore_ascii_case("text/html"))
    });
    if html {
        return "site returned an HTML access denial; check web server and security rules for /wp-json/";
    }
    if reply.body.len() <= 65536
        && let Ok(error) = serde_json::from_slice::<Value>(&reply.body)
    {
        match error.get("code").and_then(Value::as_str) {
            Some(
                "rest_cannot_create"
                | "rest_cannot_edit"
                | "rest_cannot_read"
                | "rest_cannot_view"
                | "rest_forbidden_context",
            ) => {
                return "WordPress denied this operation; check the account's permissions for this resource";
            }
            Some("rest_not_logged_in") => {
                return "WordPress did not recognize the connection; check REST authentication and Authorization header forwarding";
            }
            _ => {}
        }
    }
    "access denied; check REST API restrictions and the account's permissions"
}

pub(super) fn status_error(reply: &host::HttpResponse, write: bool) -> String {
    let status = reply.status;
    let message = match status {
        401 => "authentication failed; check the connection",
        403 => forbidden(reply),
        404 => "resource not found; check the site and ID",
        429 => "throttled; reduce request volume",
        408 => "request timed out; check the site and proxy",
        500..=599 => "WordPress or its gateway is unavailable; check service health",
        200..=299 if write => UNCERTAIN,
        _ => "request rejected; check the input and site settings",
    };
    if write && matches!(status, 408 | 500..=599) {
        format!("{message} (HTTP {status}); {UNCERTAIN}")
    } else {
        format!("{message} (HTTP {status})")
    }
}
