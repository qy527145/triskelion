//! `tsk group-admin`（别名 `tsk ga`）：分组管理员审查本组成员上传的资源。
//!
//! 走用户自己的登录态访问 `/v1/group-admin/*`，范围由服务端收敛到管辖分组。
//! 所有列表 / 详情命令都支持 `--json`，供 agent 直接解析；审查流程是
//! `skills --private` → `show` / `pull` 到本地读代码 → `publish --group` 或保持私有。

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::Deserialize;
use serde_json::{Value, json};

use super::api::HubClient;
use super::config::Config;
use super::skill::unpack_archive;
use crate::shared::doc_filename;

#[derive(Subcommand)]
pub enum GaCmd {
    /// 查看自己管辖的分组（id / 名称 / 成员数）
    Me {
        #[arg(long)]
        json: bool,
    },
    /// 列出管辖分组成员名下的技能（含私有）
    Skills {
        /// 只看私有（未公开）资源，即待审查清单
        #[arg(long, conflicts_with = "public")]
        private: bool,
        /// 只看已公开资源
        #[arg(long)]
        public: bool,
        /// 只看某个作者
        #[arg(long)]
        owner: Option<String>,
        /// 逻辑分类：skill / kb / toolchain / agent
        #[arg(long)]
        category: Option<String>,
        /// 名称 / 描述 / 标签关键字
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 列出管辖分组成员名下的 MCP（含私有）
    Mcps {
        #[arg(long, conflicts_with = "public")]
        private: bool,
        #[arg(long)]
        public: bool,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 查看技能详情与说明书（--mcp 查看 MCP 清单）：tsk ga show <owner>/<name>
    Show {
        package: String,
        #[arg(long)]
        mcp: bool,
        #[arg(long)]
        json: bool,
    },
    /// 下载并解压技能包到本地审查：tsk ga pull <owner>/<name>[@version]
    Pull {
        package: String,
        /// 解压到的父目录（默认 ./tsk-review，最终落在 <dir>/<owner>/<name>）
        #[arg(long)]
        dir: Option<PathBuf>,
        /// 目标目录已存在时先清空
        #[arg(long)]
        force: bool,
    },
    /// 审查通过：公开给自己管辖的分组（--group 可重复，填 id 或名称；只管一个分组时可省略）
    Publish {
        package: String,
        #[arg(long = "group", value_delimiter = ',')]
        groups: Vec<String>,
        #[arg(long)]
        mcp: bool,
    },
    /// 收回为私有（仅作者本人可见）
    Unpublish {
        package: String,
        #[arg(long)]
        mcp: bool,
    },
}

#[derive(Deserialize, Clone)]
struct Group {
    id: i64,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    users: i64,
}

#[derive(Deserialize)]
struct Me {
    username: String,
    groups: Vec<Group>,
}

pub fn run(cmd: GaCmd) -> Result<()> {
    let cfg = Config::load();
    let (hub, token) = cfg.require_auth()?;
    let api = HubClient::new(hub, Some(token));
    match cmd {
        GaCmd::Me { json } => me(&api, json),
        GaCmd::Skills { private, public, owner, category, query, json } => {
            let filter = Filter::new(private, public, owner, category, query);
            skills(&api, &filter, json)
        }
        GaCmd::Mcps { private, public, owner, json } => {
            let filter = Filter::new(private, public, owner, None, None);
            mcps(&api, &filter, json)
        }
        GaCmd::Show { package, mcp, json } => {
            let (owner, name, _) = split_spec(&package)?;
            if mcp { show_mcp(&api, &owner, &name, json) } else { show_skill(&api, &owner, &name, json) }
        }
        GaCmd::Pull { package, dir, force } => pull(&api, &package, dir, force),
        GaCmd::Publish { package, groups, mcp } => publish(&api, &package, &groups, mcp),
        GaCmd::Unpublish { package, mcp } => unpublish(&api, &package, mcp),
    }
}

fn load_me(api: &HubClient) -> Result<Me> {
    let v = api.ga_get("/me")?;
    serde_json::from_value(v).context("解析 /v1/group-admin/me 响应")
}

fn me(api: &HubClient, json: bool) -> Result<()> {
    let v = api.ga_get("/me")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let me: Me = serde_json::from_value(v)?;
    println!("{} 管辖 {} 个分组：", me.username, me.groups.len());
    for g in &me.groups {
        let desc = if g.description.is_empty() { String::new() } else { format!("  {}", g.description) };
        println!("  [{}] {}  {} 人{}", g.id, g.name, g.users, desc);
    }
    Ok(())
}

struct Filter {
    visibility: Option<&'static str>,
    owner: Option<String>,
    category: Option<String>,
    query: Option<String>,
}

impl Filter {
    fn new(
        private: bool,
        public: bool,
        owner: Option<String>,
        category: Option<String>,
        query: Option<String>,
    ) -> Self {
        let visibility = match (private, public) {
            (true, _) => Some("private"),
            (_, true) => Some("public"),
            _ => None,
        };
        Filter {
            visibility,
            owner: owner.filter(|s| !s.trim().is_empty()),
            category: category.filter(|s| !s.trim().is_empty()),
            query: query.map(|s| s.to_lowercase()).filter(|s| !s.trim().is_empty()),
        }
    }

    fn keep(&self, item: &Value) -> bool {
        let field = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or("");
        if let Some(v) = self.visibility {
            if field("visibility") != v {
                return false;
            }
        }
        if let Some(o) = &self.owner {
            if field("owner") != o {
                return false;
            }
        }
        if let Some(c) = &self.category {
            if field("category") != c {
                return false;
            }
        }
        if let Some(q) = &self.query {
            let tags = item
                .get("tags")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            let hay = format!("{} {} {}", field("name"), field("description"), tags).to_lowercase();
            if !hay.contains(q.as_str()) {
                return false;
            }
        }
        true
    }

    fn apply(&self, v: Value) -> Vec<Value> {
        match v {
            Value::Array(items) => items.into_iter().filter(|i| self.keep(i)).collect(),
            _ => Vec::new(),
        }
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn scope_label(group_visibility: &str, groups: &[Group]) -> String {
    if group_visibility == "all" {
        return "所有分组".into();
    }
    let ids: Vec<i64> = serde_json::from_str(group_visibility).unwrap_or_default();
    if ids.is_empty() {
        return "无分组".into();
    }
    ids.iter()
        .map(|id| {
            groups
                .iter()
                .find(|g| g.id == *id)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| format!("#{id}"))
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn visibility_label(item: &Value, groups: &[Group]) -> String {
    match str_of(item, "visibility") {
        "public" => format!("public→{}", scope_label(str_of(item, "group_visibility"), groups)),
        other => other.to_string(),
    }
}

fn skills(api: &HubClient, filter: &Filter, json: bool) -> Result<()> {
    let items = filter.apply(api.ga_get("/skills")?);
    if json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(());
    }
    if items.is_empty() {
        println!("(没有符合条件的技能)");
        return Ok(());
    }
    let groups = load_me(api)?.groups;
    println!("共 {} 个技能：", items.len());
    for s in &items {
        let size = s.get("archive_size").and_then(Value::as_u64).unwrap_or(0);
        let has_archive = s.get("has_archive").and_then(Value::as_bool).unwrap_or(false);
        let arch = if has_archive { format!("📦{}", human_size(size)) } else { "(纯文本)".into() };
        println!(
            "  {}/{}  v{}  [{}]  {}  {}  {}",
            str_of(s, "owner"),
            str_of(s, "name"),
            str_of(s, "version"),
            str_of(s, "category"),
            visibility_label(s, &groups),
            arch,
            str_of(s, "updated_at"),
        );
        let desc = str_of(s, "description").lines().next().unwrap_or("");
        if !desc.is_empty() {
            println!("      {desc}");
        }
    }
    Ok(())
}

fn mcps(api: &HubClient, filter: &Filter, json: bool) -> Result<()> {
    let items = filter.apply(api.ga_get("/mcps")?);
    if json {
        println!("{}", serde_json::to_string_pretty(&items)?);
        return Ok(());
    }
    if items.is_empty() {
        println!("(没有符合条件的 MCP)");
        return Ok(());
    }
    let groups = load_me(api)?.groups;
    println!("共 {} 个 MCP：", items.len());
    for m in &items {
        println!(
            "  {}/{}  v{}  [{}/{}]  {}  {}",
            str_of(m, "owner"),
            str_of(m, "name"),
            str_of(m, "version"),
            str_of(m, "runtime"),
            str_of(m, "protocol"),
            visibility_label(m, &groups),
            str_of(m, "updated_at"),
        );
        let target = m
            .get("manifest")
            .map(|mf| {
                let url = str_of(mf, "url");
                if url.is_empty() { str_of(mf, "command").to_string() } else { url.to_string() }
            })
            .unwrap_or_default();
        if !target.is_empty() {
            println!("      {target}");
        }
    }
    Ok(())
}

fn show_skill(api: &HubClient, owner: &str, name: &str, json: bool) -> Result<()> {
    let s = api.ga_get(&format!("/skills/{owner}/{name}"))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&s)?);
        return Ok(());
    }
    let groups = load_me(api)?.groups;
    println!(
        "# {}/{}  v{}  [{}]  {}",
        owner,
        name,
        str_of(&s, "version"),
        str_of(&s, "category"),
        visibility_label(&s, &groups),
    );
    let list = |k: &str| {
        s.get(k)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    for (label, key) in [("标签", "tags"), ("依赖 MCP", "mcp_dependencies"), ("倾向工具", "preferred_tools"), ("全部版本", "versions")] {
        let v = list(key);
        if !v.is_empty() {
            println!("{label}: {v}");
        }
    }
    let has_archive = s.get("has_archive").and_then(Value::as_bool).unwrap_or(false);
    if has_archive {
        let size = s.get("archive_size").and_then(Value::as_u64).unwrap_or(0);
        println!("压缩体: {}（tsk ga pull {owner}/{name} 下载到本地审查）", human_size(size));
    }
    println!("更新于: {}", str_of(&s, "updated_at"));
    let doc = doc_filename(str_of(&s, "category"));
    println!("\n----- {doc} -----\n{}", str_of(&s, "skill_md"));
    Ok(())
}

fn find_mcp(api: &HubClient, owner: &str, name: &str) -> Result<Value> {
    match api.ga_get("/mcps")? {
        Value::Array(items) => items
            .into_iter()
            .find(|m| str_of(m, "owner") == owner && str_of(m, "name") == name)
            .ok_or_else(|| anyhow::anyhow!("未找到 MCP {owner}/{name}，或作者不在你管辖的分组内")),
        _ => bail!("解析 MCP 列表失败"),
    }
}

fn show_mcp(api: &HubClient, owner: &str, name: &str, json: bool) -> Result<()> {
    let m = find_mcp(api, owner, name)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&m)?);
        return Ok(());
    }
    let groups = load_me(api)?.groups;
    println!(
        "# {}/{}  v{}  [{}/{}]  {}",
        owner,
        name,
        str_of(&m, "version"),
        str_of(&m, "runtime"),
        str_of(&m, "protocol"),
        visibility_label(&m, &groups),
    );
    println!("更新于: {}", str_of(&m, "updated_at"));
    println!("\n----- manifest -----");
    println!("{}", serde_json::to_string_pretty(m.get("manifest").unwrap_or(&Value::Null))?);
    Ok(())
}

fn pull(api: &HubClient, package: &str, dir: Option<PathBuf>, force: bool) -> Result<()> {
    let (owner, name, version) = split_spec(package)?;
    let s = api.ga_get(&format!("/skills/{owner}/{name}"))?;
    let target = dir.unwrap_or_else(|| PathBuf::from("tsk-review")).join(&owner).join(&name);
    if target.exists() {
        if !force {
            bail!("目标目录已存在：{}（加 --force 覆盖）", target.display());
        }
        std::fs::remove_dir_all(&target).with_context(|| format!("清空 {}", target.display()))?;
    }
    std::fs::create_dir_all(&target).with_context(|| format!("创建 {}", target.display()))?;

    let has_archive = s.get("has_archive").and_then(Value::as_bool).unwrap_or(false);
    if has_archive {
        let bytes = api.ga_skill_archive(&owner, &name, version.as_deref())?;
        unpack_archive(&bytes, &target).with_context(|| format!("解压到 {}", target.display()))?;
    } else {
        if version.is_some() {
            bail!("{owner}/{name} 是纯文本说明书包，没有可按版本下载的压缩体");
        }
        let doc = doc_filename(str_of(&s, "category"));
        std::fs::write(target.join(doc), str_of(&s, "skill_md"))
            .with_context(|| format!("写入 {}", target.join(doc).display()))?;
    }
    let ver = version.unwrap_or_else(|| str_of(&s, "version").to_string());
    println!("✓ 已下载 {owner}/{name} v{ver} → {}", target.display());
    Ok(())
}

fn resolve_groups(api: &HubClient, wanted: &[String]) -> Result<Vec<i64>> {
    let mine = load_me(api)?.groups;
    let wanted: Vec<&str> = wanted.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    if wanted.is_empty() {
        return match mine.as_slice() {
            [only] => Ok(vec![only.id]),
            _ => {
                let names: Vec<String> = mine.iter().map(|g| format!("[{}] {}", g.id, g.name)).collect();
                bail!("你管辖多个分组，请用 --group 指定公开给哪些：{}", names.join("、"))
            }
        };
    }
    wanted
        .into_iter()
        .map(|w| {
            mine.iter()
                .find(|g| g.name == w || w.parse::<i64>().ok() == Some(g.id))
                .map(|g| g.id)
                .ok_or_else(|| anyhow::anyhow!("分组 `{w}` 不在你的管辖范围内（tsk ga me 查看）"))
        })
        .collect()
}

fn resource_path(owner: &str, name: &str, mcp: bool) -> String {
    let kind = if mcp { "mcps" } else { "skills" };
    format!("/{kind}/{owner}/{name}")
}

fn publish(api: &HubClient, package: &str, groups: &[String], mcp: bool) -> Result<()> {
    let (owner, name, _) = split_spec(package)?;
    let ids = resolve_groups(api, groups)?;
    api.ga_patch(
        &resource_path(&owner, &name, mcp),
        &json!({ "visibility": "public", "group_ids": ids }),
    )?;
    let mine = load_me(api)?.groups;
    let names: Vec<String> = ids
        .iter()
        .filter_map(|id| mine.iter().find(|g| g.id == *id).map(|g| g.name.clone()))
        .collect();
    println!("✓ 已公开 {owner}/{name} → {}", names.join(","));
    Ok(())
}

fn unpublish(api: &HubClient, package: &str, mcp: bool) -> Result<()> {
    let (owner, name, _) = split_spec(package)?;
    api.ga_patch(&resource_path(&owner, &name, mcp), &json!({ "visibility": "private" }))?;
    println!("✓ 已收回 {owner}/{name} 为私有");
    Ok(())
}

/// 分组管理员审查的是别人的资源，owner 必须显式给出。
fn split_spec(package: &str) -> Result<(String, String, Option<String>)> {
    let (rest, version) = match package.rsplit_once('@') {
        Some((rest, v)) if !v.is_empty() && !rest.is_empty() => (rest, Some(v.to_string())),
        _ => (package, None),
    };
    match rest.split_once('/') {
        Some((o, n)) if !o.is_empty() && !n.is_empty() => Ok((o.to_string(), n.to_string(), version)),
        _ => bail!("请用 <owner>/<name>[@version] 指定资源，如 alice/my-skill"),
    }
}

fn human_size(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut f = n as f64;
    let mut i = 0;
    while f >= 1024.0 && i < U.len() - 1 {
        f /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{f:.1} {}", U[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(id: i64, name: &str) -> Group {
        Group { id, name: name.into(), description: String::new(), users: 0 }
    }

    #[test]
    fn split_spec_requires_owner() {
        assert!(split_spec("my-skill").is_err());
        assert_eq!(split_spec("alice/x").unwrap(), ("alice".into(), "x".into(), None));
        assert_eq!(
            split_spec("alice/x@1.2.0").unwrap(),
            ("alice".into(), "x".into(), Some("1.2.0".into()))
        );
    }

    #[test]
    fn filter_private_and_query() {
        let items = json!([
            {"owner":"alice","name":"a","visibility":"private","category":"skill","description":"OA 工时","tags":[]},
            {"owner":"bob","name":"b","visibility":"public","category":"kb","description":"","tags":["oa"]},
        ]);
        let f = Filter::new(true, false, None, None, None);
        let kept = f.apply(items.clone());
        assert_eq!(kept.len(), 1);
        assert_eq!(str_of(&kept[0], "name"), "a");

        let f = Filter::new(false, false, None, None, Some("OA".into()));
        assert_eq!(f.apply(items.clone()).len(), 2);

        let f = Filter::new(false, false, Some("bob".into()), Some("skill".into()), None);
        assert!(f.apply(items).is_empty());
    }

    #[test]
    fn scope_label_names_known_groups() {
        let groups = vec![g(1, "研发一部")];
        assert_eq!(scope_label("all", &groups), "所有分组");
        assert_eq!(scope_label("[1,9]", &groups), "研发一部,#9");
        assert_eq!(scope_label("[]", &groups), "无分组");
    }
}
