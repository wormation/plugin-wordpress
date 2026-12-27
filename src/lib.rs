use scraper::Html;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::Cell;
#[cfg(test)]
use tests::host;
use url::Url;
use wormation_plugin_sdk::guest_v3::{self as api, *};

mod operations;
mod schema;
mod upload;

const KIND: &str = "wordpress.content";
const UPLOAD: &str = "wordpress.upload";
const ICON: &str = "plugin:wordpress";
// Leave room to return a warning before the default 30 s worker deadline.
const WRITE_TIMEOUT_MS: u32 = 29_000;
const MAX_REPLY_BYTES: usize = 2 * 1024 * 1024;
const MAX_OUTPUT_ITEMS: usize = 100_000;
const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Budget {
    items: usize,
    bytes: usize,
}

impl Budget {
    const EMPTY: Self = Self { items: 0, bytes: 2 }; // JSON array delimiters

    fn account(&mut self, items: &[String]) -> Result<(), &'static str> {
        if self.items + items.len() > MAX_OUTPUT_ITEMS {
            return Err("WordPress output exceeds 100,000 items");
        }
        let mut bytes = self.bytes;
        for (index, item) in items.iter().enumerate() {
            bytes += item.len() + usize::from(self.items + index != 0);
            if bytes > MAX_OUTPUT_BYTES {
                return Err("WordPress output exceeds 16 MiB");
            }
        }
        self.bytes = bytes;
        self.items += items.len();
        Ok(())
    }
}

// Protocol v3 uses one fresh guest instance for all windows of an execution.
thread_local! {
    static BUDGET: Cell<Budget> = const { Cell::new(Budget::EMPTY) };
}

struct WordPress;

impl api::exports::wormation::node::node::Guest for WordPress {
    fn descriptors() -> Vec<Descriptor> {
        vec![
            Descriptor {
                kind: KIND.into(),
                display_name: "WordPress".into(),
                category: "Integrations".into(),
                description: "Manage posts, pages, media and users. Find categories and tags."
                    .into(),
                icon: ICON.into(),
                inputs: vec!["main".into()],
                outputs: vec!["main".into()],
                dynamic_outputs: false,
                automatic_retry: false,
                requires: vec![Capability::Batch, Capability::Http, Capability::Expressions],
                config_schema: schema::fields().to_string(),
            },
            Descriptor {
                kind: UPLOAD.into(),
                display_name: "WordPress Upload Media".into(),
                category: "Integrations".into(),
                description: "Upload a file from this run to the WordPress media library.".into(),
                icon: ICON.into(),
                inputs: vec!["main".into()],
                outputs: vec!["main".into()],
                dynamic_outputs: false,
                automatic_retry: false,
                requires: vec![Capability::BinaryUpload, Capability::Expressions],
                config_schema: schema::upload().to_string(),
            },
        ]
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        if !matches!(kind.as_str(), KIND | UPLOAD) || ctx.resumed {
            return Err(NodeError::Config(
                "Expected a fresh WordPress invocation".into(),
            ));
        }
        let config: Value = serde_json::from_str(&ctx.config)
            .map_err(|_| NodeError::Config("Invalid configuration".into()))?;
        let base = site(&config).map_err(NodeError::Config)?;
        if kind == UPLOAD {
            return upload::execute(&base, ctx);
        }
        let batch = ctx
            .batch
            .ok_or_else(|| NodeError::Config("Expected a batch window".into()))?;
        let name = config
            .get("operation")
            .map_or(Some("find"), Value::as_str)
            .ok_or_else(|| NodeError::Config("Select a WordPress operation".into()))?;
        let plan = operations::Plan::new(name, &config, batch.total).map_err(NodeError::Config)?;
        let mut budget = if batch.offset == 0 {
            Budget::EMPTY
        } else {
            BUDGET.get()
        };
        let mut rows = Vec::new();
        for port in ctx.inputs.iter().filter(|p| p.port == "main") {
            let items: Vec<serde::de::IgnoredAny> = serde_json::from_str(&port.items)
                .map_err(|_| NodeError::Config("Invalid input".into()))?;
            for index in 0..items.len() {
                let source = Source {
                    port: "main".into(),
                    index: batch.offset + index as u32,
                };
                match plan.request(&base, &source) {
                    Ok(items) => {
                        budget.account(&items).map_err(|limit| {
                            NodeError::Execution(if plan.write() {
                                format!("{limit}; {}", operations::UNCERTAIN)
                            } else {
                                limit.into()
                            })
                        })?;
                        rows.extend(items.into_iter().map(|item| {
                            Outcome::Item(OutputItem {
                                port: "main".into(),
                                item,
                                origin: Some(source.clone()),
                            })
                        }));
                    }
                    Err(error) => {
                        rows.push(Outcome::Failure(ItemError {
                            origin: source,
                            message: format!("WordPress {name}: {error}"),
                        }));
                        if !ctx.collect_item_errors {
                            break;
                        }
                    }
                }
            }
        }
        BUDGET.set(budget);
        Ok(NodeResult::Output(rows))
    }
}
api::export_v3!(WordPress with_types_in api);

#[cfg(test)]
mod tests;

fn site(config: &Value) -> Result<Url, String> {
    let auth = &config["credential"];
    let raw = auth["url"]
        .as_str()
        .filter(|_| matches!(auth["type"].as_str(), Some("basic" | "bearer")))
        .ok_or("Select a WordPress connection with an HTTPS site URL")?;
    // A copied 0.2.0 draft may still carry a site. Never use it as a destination.
    literal(config, "siteOrigin")?;
    if let Some(old) = config.get("siteOrigin") {
        let old = old
            .as_str()
            .ok_or("Remove the old siteOrigin setting")?
            .trim();
        if !old.is_empty() && old.strip_suffix('/').unwrap_or(old) != raw {
            return Err("The connection differs from the old WordPress site. Verify the site before removing siteOrigin.".into());
        }
    }
    let site = Url::parse(raw).map_err(|_| "Invalid WordPress site URL")?;
    if site.scheme() != "https"
        || !site.username().is_empty()
        || site.password().is_some()
        || site.query().is_some()
        || site.fragment().is_some()
        || site.as_str().trim_end_matches('/') != raw
        || site.path().contains('%')
        || site.path().contains("//")
    {
        return Err("Use a canonical HTTPS WordPress site URL".into());
    }
    Ok(site)
}

fn concrete_mime(value: &str) -> bool {
    !value.contains(['*', ',', ';'])
        && !value.contains(char::is_control)
        && value.parse::<mime::Mime>().is_ok()
}

fn literal(config: &Value, key: &str) -> Result<(), String> {
    if config["$expressions"].get(key).is_some() {
        return Err(format!("Use a literal {key}"));
    }
    Ok(())
}

fn render(key: &str, source: &Source) -> Result<Value, String> {
    let raw = host::render(key, source).map_err(|_| format!("Check the expression for {key}"))?;
    serde_json::from_str(&raw).map_err(|_| format!("Invalid {key}"))
}

fn positive(key: &str, source: &Source) -> Result<u64, String> {
    let value = render(key, source)?;
    positive_id(key, &value)
}

fn positive_id(key: &str, value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .or_else(|| {
            let s = value.as_str()?.trim();
            s.bytes()
                .all(|c| c.is_ascii_digit())
                .then(|| s.parse().ok())?
        })
        .filter(|v| *v > 0)
        .ok_or_else(|| format!("invalid {key}"))
}

#[derive(Deserialize)]
struct Post {
    id: u64,
    link: String,
    title: Rendered,
    content: Rendered,
}
#[derive(Deserialize)]
struct Rendered {
    rendered: String,
}

fn plain_text(source: &str) -> String {
    // Plain titles, names and unmarked content need no DOM or word vector.
    let mut result = String::new();
    let mut append = |text: &str| {
        for word in text.split_whitespace() {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(word);
        }
    };
    if !source.contains(['<', '&', '\0']) {
        append(source);
        return result;
    }
    let fragment = Html::parse_fragment(source);
    fragment
        .root_element()
        .descendants()
        .filter_map(|node| {
            let text = node.value().as_text()?;
            let hidden = node.ancestors().any(|a| {
                a.value().as_element().is_some_and(|e| {
                    matches!(
                        e.name(),
                        "script"
                            | "style"
                            | "template"
                            | "iframe"
                            | "noscript"
                            | "object"
                            | "embed"
                    )
                })
            });
            (!hidden).then_some(text.text.as_ref())
        })
        .for_each(append);
    result
}

impl Post {
    fn into_item(self) -> Result<Value, String> {
        let url = Url::parse(&self.link).map_err(|_| "invalid WordPress post link")?;
        if self.id == 0
            || !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("invalid WordPress post ID or link".into());
        }
        Ok(
            json!({"id":self.id,"link":self.link,"title":plain_text(&self.title.rendered),"content":plain_text(&self.content.rendered)}),
        )
    }
}
