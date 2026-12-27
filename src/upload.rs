use super::*;
use operations::{MEDIA_FIELDS, Resource, UNCERTAIN};

struct File {
    source: Source,
    id: String,
    metadata: String,
}

fn prepare(row: &Value, index: u32) -> Result<File, String> {
    let source = Source {
        port: "main".into(),
        index,
    };
    let id = row["binary"]["id"]
        .as_str()
        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
        .ok_or("Provide binary.id from this run")?;
    // Reject known oversized files before any POST. The worker independently
    // checks the stored size even if the input omits or changes this hint.
    if row["binary"]["size"]
        .as_u64()
        .is_some_and(|size| size > 5_000_000)
    {
        return Err("File exceeds 5,000,000 bytes; reduce its size before uploading".into());
    }
    let name = render("filename", &source)?;
    let filename = name
        .as_str()
        .filter(|s| {
            (1..=255).contains(&s.len())
                && !matches!(*s, "." | "..")
                && !s.trim().is_empty()
                && !s.contains(['/', '\\', '"'])
                && !s.contains(char::is_control)
        })
        .ok_or("Provide a filename without path components (1–255 bytes)")?;
    let content = render("contentType", &source)?;
    let media = content
        .as_str()
        .filter(|s| concrete_mime(s))
        .ok_or("Provide a concrete MIME type such as image/jpeg")?;
    Ok(File {
        source,
        id: id.into(),
        metadata: json!({"format":"form-data","field":"file",
        "filename":filename,"mediaType":media})
        .to_string(),
    })
}

fn send(request: &host::HttpRequest, file: &File) -> Result<Value, String> {
    let reply = host::upload(request, &file.source, &file.id, &file.metadata).map_err(|_| {
        format!("Check the upload grants, run-local file and 5,000,000-byte limit; {UNCERTAIN}")
    })?;
    if reply.status != 201 {
        return Err(operations::status_error(&reply, true));
    }
    let invalid = || format!("Invalid media receipt (HTTP 201); {UNCERTAIN}");
    let row = serde_json::from_slice(&reply.body).map_err(|_| invalid())?;
    Resource::Media
        .project(row, true, None, false)
        .map_err(|_| invalid())
}

pub(super) fn execute(base: &Url, ctx: Context) -> Result<NodeResult, NodeError> {
    if ctx.batch.is_some() {
        return Err(NodeError::Config(
            "Upload Media requires a WordPress connection and no batching".into(),
        ));
    }
    let input = ctx
        .inputs
        .iter()
        .find(|p| p.port == "main")
        .map_or("[]", |p| p.items.as_str());
    let rows: Vec<Value> = serde_json::from_str(input)
        .map_err(|_| NodeError::Config("Invalid upload inputs".into()))?;
    if rows.len() > 16 {
        return Err(NodeError::Config(
            "Split uploads into at most 16 files".into(),
        ));
    }
    let files = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            prepare(row, i as u32)
                .map_err(|e| NodeError::Config(format!("WordPress upload item {i}: {e}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut url = base.clone();
    url.set_path(&format!(
        "{}/wp-json/wp/v2/media",
        base.path().trim_end_matches('/')
    ));
    url.query_pairs_mut().append_pair("_fields", MEDIA_FIELDS);
    let request = host::HttpRequest {
        url: url.into(),
        method: "POST".into(),
        headers: vec![],
        body: None,
        timeout_ms: WRITE_TIMEOUT_MS,
        max_response_bytes: 65536,
    };
    let mut output = Vec::new();
    for file in files {
        match send(&request, &file) {
            Ok(value) => output.push(Outcome::Item(OutputItem {
                port: "main".into(),
                origin: Some(file.source),
                item: value.to_string(),
            })),
            Err(error) => {
                output.push(Outcome::Failure(ItemError {
                    origin: file.source,
                    message: format!("WordPress upload: {error}"),
                }));
                if !ctx.collect_item_errors {
                    break;
                }
            }
        }
    }
    Ok(NodeResult::Output(output))
}
