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

const KIND: &str = "wordpress.content";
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

    fn encode(&mut self, values: Vec<Value>) -> Result<Vec<String>, &'static str> {
        if self.items + values.len() > MAX_OUTPUT_ITEMS {
            return Err("WordPress output exceeds 100,000 items");
        }
        let mut encoded = Vec::with_capacity(values.len());
        let mut bytes = self.bytes;
        for value in values {
            let item = value.to_string();
            bytes += item.len() + usize::from(self.items != 0 || !encoded.is_empty());
            if bytes > MAX_OUTPUT_BYTES {
                return Err("WordPress output exceeds 16 MiB");
            }
            encoded.push(item);
        }
        self.bytes = bytes;
        self.items += encoded.len();
        Ok(encoded)
    }
}

// Protocol v3 uses one fresh guest instance for all windows of an execution.
thread_local! {
    static BUDGET: Cell<Budget> = const { Cell::new(Budget::EMPTY) };
}

struct WordPress;

impl api::exports::wormation::node::node::Guest for WordPress {
    fn descriptors() -> Vec<Descriptor> {
        vec![Descriptor{kind:KIND.into(),display_name:"WordPress".into(),category:"Integrations".into(),
            description:"Read, create and update WordPress posts, pages and users. Find categories and tags.".into(),
            icon:"newspaper".into(),inputs:vec!["main".into()],outputs:vec!["main".into()],
            dynamic_outputs:false,automatic_retry:false,requires:vec![Capability::Batch,Capability::Http,Capability::Expressions],
            config_schema:schema::fields().to_string()}]
    }
    fn output_ports(_: String, _: String) -> Vec<String> {
        vec!["main".into()]
    }
    fn execute(kind: String, ctx: Context) -> Result<NodeResult, NodeError> {
        if kind != KIND || ctx.resumed {
            return Err(NodeError::Config(
                "Expected a fresh WordPress invocation".into(),
            ));
        }
        let batch = ctx
            .batch
            .ok_or_else(|| NodeError::Config("Expected a batch window".into()))?;
        let config: Value = serde_json::from_str(&ctx.config)
            .map_err(|_| NodeError::Config("Invalid configuration".into()))?;
        let base = site(&config).map_err(NodeError::Config)?;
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
                    Ok(values) => {
                        let items = budget.encode(values).map_err(|limit| {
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
    let raw = config["siteOrigin"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .trim_end_matches('/');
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
    let auth = &config["credential"];
    if !(auth.is_null()
        || auth == ""
        || (matches!(auth["type"].as_str(), Some("basic" | "bearer")) && auth["url"] == raw))
    {
        return Err("Select a credential matching the WordPress site URL".into());
    }
    Ok(site)
}

fn render(key: &str, source: &Source) -> Result<Value, String> {
    serde_json::from_str(&host::render(key, source)?).map_err(|_| format!("Invalid {key}"))
}

fn positive(key: &str, source: &Source) -> Result<u64, String> {
    let value = render(key, source)?;
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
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
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ")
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
