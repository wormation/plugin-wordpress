use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Resource {
    Posts,
    Pages,
    Users,
    Categories,
    Tags,
}
#[derive(Clone, Copy, PartialEq)]
enum Action {
    List,
    Get,
    Create,
    Update,
}

pub(super) struct Plan<'a> {
    name: &'a str,
    config: &'a Value,
    resource: Resource,
    action: Action,
    all: bool,
    grouped: bool,
    size: u64,
}

const LARGE: &str =
    "collection exceeds limits; choose One page with Grouped page and follow nextPage";
pub(super) const UNCERTAIN: &str = "write may have succeeded; check WordPress before retrying";
const INVALID: &str = "invalid WordPress response";

impl Resource {
    fn path(self) -> &'static str {
        match self {
            Self::Posts => "posts",
            Self::Pages => "pages",
            Self::Users => "users",
            Self::Categories => "categories",
            Self::Tags => "tags",
        }
    }
    fn fields(self, write: bool) -> &'static str {
        match self {
            Self::Users => "id,name,slug,link",
            Self::Categories | Self::Tags => "id,name,slug",
            _ if write => "id,link,status,slug",
            _ => "id,link,title,content",
        }
    }
    fn project(self, row: Value, write: bool, expected: Option<u64>) -> Result<Value, String> {
        let id = row["id"]
            .as_u64()
            .filter(|v| *v > 0 && expected.is_none_or(|e| e == *v))
            .ok_or(INVALID)?;
        let string = |key: &str| row[key].as_str().ok_or(INVALID);
        if matches!(self, Self::Categories | Self::Tags) {
            return Ok(json!({"id":id,"name":plain_text(string("name")?),"slug":string("slug")?}));
        }
        if !write && self != Self::Users {
            return serde_json::from_value::<Post>(row)
                .map_err(|_| INVALID)?
                .into_item();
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
    config.get(key).map_or(Ok(default), |v| {
        v.as_str().ok_or_else(|| format!("invalid {key}"))
    })
}

impl<'a> Plan<'a> {
    pub(super) fn new(name: &'a str, config: &'a Value, total: u32) -> Result<Self, String> {
        use Action::*;
        use Resource::*;
        let (resource, action) = match name {
            "find" => (Posts, List),
            "get" => (Posts, Get),
            "findPages" => (Pages, List),
            "findUsers" => (Users, List),
            "findTags" => (Tags, List),
            "findCategories" => (Categories, List),
            "getPage" => (Pages, Get),
            "getUser" => (Users, Get),
            "createPost" => (Posts, Create),
            "updatePost" => (Posts, Update),
            "createPage" => (Pages, Create),
            "updatePage" => (Pages, Update),
            "createUser" => (Users, Create),
            "updateUser" => (Users, Update),
            _ => return Err("select a WordPress operation".into()),
        };
        let mut plan = Self {
            name,
            config,
            resource,
            action,
            all: false,
            grouped: false,
            size: 10,
        };
        if action == List {
            if let Some(value) = config.get("groupedPage") {
                plan.grouped = value.as_bool().ok_or("Grouped page must be a boolean")?;
            }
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
        if matches!(action, Get | Update) && setting(config, plan.id_key(), "")?.trim().is_empty() {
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
            } else if !matches!(
                setting(config, "status", "default")?,
                "default" | "draft" | "pending" | "private" | "publish"
            ) {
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

    fn body(&self, scope: &Source) -> Result<Value, String> {
        let mut body = json!({});
        let create = self.action == Action::Create;
        if self.resource == Resource::Users {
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
            if self.resource == Resource::Posts {
                for (key, field) in [("categoryIds", "categories"), ("tagIds", "tags")] {
                    let Some(raw) = self.config.get(key) else {
                        continue;
                    };
                    let ids = match raw {
                        Value::String(s) if s.trim().is_empty() => continue,
                        Value::String(s) if s.contains("{{") => {
                            render(key, scope).map_err(|_| format!("invalid {key}"))?
                        }
                        Value::String(s) => {
                            serde_json::from_str(s).map_err(|_| format!("invalid {key}"))?
                        }
                        _ => raw.clone(),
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

    pub(super) fn request(&self, origin: &Url, scope: &Source) -> Result<Vec<Value>, String> {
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
            if self.name != "get" {
                expected = Some(id);
            }
        } else {
            url.set_path(&path);
        }
        url.query_pairs_mut()
            .append_pair("_fields", self.resource.fields(write));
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
        let (body, _) = send(url, payload)?;
        let result = self.resource.project(body, write, expected).map_err(|e| {
            if write {
                format!("{e}; {UNCERTAIN}")
            } else {
                e
            }
        })?;
        if password.is_some_and(|secret| result.to_string().contains(&secret)) {
            return Err(UNCERTAIN.into());
        }
        Ok(vec![result])
    }

    fn list(&self, mut url: Url, scope: &Source) -> Result<Vec<Value>, String> {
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
            let (body, headers) = send(request, None)?;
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
                let row = self.resource.project(value, false, None)?;
                if self.all {
                    bytes += row.to_string().len() + usize::from(!rows.is_empty());
                    if bytes > MAX_REPLY_BYTES {
                        return Err(LARGE.into());
                    }
                }
                rows.push(row);
            }
            let next = total.filter(|last| page < *last).map(|_| page + 1);
            if !self.all || next.is_none() {
                if self.grouped {
                    let mut group = json!({"nextPage":next});
                    group[self.resource.path()] = Value::Array(rows);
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

fn send(url: Url, body: Option<Vec<u8>>) -> Result<(Value, Headers), String> {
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
        timeout_ms: 30000,
        max_response_bytes: MAX_REPLY_BYTES as u32,
    })
    .map_err(|e| {
        if write {
            format!("{e}; {UNCERTAIN}")
        } else {
            e
        }
    })?;
    if !(200..300).contains(&reply.status) {
        let message = match reply.status {
            401 => "authentication failed",
            403 => "permission denied",
            404 => "resource not found",
            429 => "throttled",
            500..=599 if write => UNCERTAIN,
            _ => "request rejected",
        };
        return Err(format!("{message} (HTTP {})", reply.status));
    }
    let value =
        serde_json::from_slice(&reply.body).map_err(|_| if write { UNCERTAIN } else { INVALID })?;
    Ok((value, reply.headers))
}
