export type Runtime = "local" | "remote";
export type Protocol = "stdio" | "sse" | "streamable";

export interface McpManifest {
  resource_type: string;
  name: string;
  description: string;
  version: string;
  runtime: Runtime;
  protocol: Protocol;
  url?: string;
  command?: string;
  env?: Record<string, string>;
  headers?: Record<string, string>;
}

export interface JsonSchema {
  type?: string;
  description?: string;
  properties?: Record<string, JsonSchema>;
  required?: string[];
  items?: JsonSchema;
}

export interface ToolMeta {
  name: string;
  description: string;
  input_schema?: JsonSchema;
}

export interface McpInfo {
  owner: string;
  name: string;
  visibility: string;
  /** 上传/重发布时可见性被管理员上传策略改写成 private（请求要求 public 时）。 */
  visibility_forced_private?: boolean;
  /** 服务端的提示信息（如「已按策略存为私有」）。 */
  warnings?: string[];
  version: string;
  manifest: McpManifest;
  tools?: ToolMeta[];
  labels?: string[];
  likes: number;
  favorites: number;
  liked: boolean;
  favorited: boolean;
  updated_at: string;
}

export interface SecretInfo {
  key: string;
  updated_at: string;
}

// --------------------------------------------------------------------------
// 技能市场（Skill marketplace）
// --------------------------------------------------------------------------

/** 逻辑分类：万物皆 Skill，category 仅是分类标签。 */
export type SkillCategory = "skill" | "kb" | "toolchain" | "agent";

export const SKILL_CATEGORIES: { id: SkillCategory; label: string }[] = [
  { id: "skill", label: "技能" },
  { id: "kb", label: "知识库" },
  { id: "toolchain", label: "工具链" },
  { id: "agent", label: "Agent" },
];

export function categoryLabel(c: string): string {
  return SKILL_CATEGORIES.find((x) => x.id === c)?.label ?? c;
}

/**
 * 该分类对应的「能力说明书」文件名。agent 分类用 AGENT.md，其余用 SKILL.md。
 * 服务端始终以 skill_md 字段承载其全文，文件名仅用于市场展示与本地打包。
 */
export function docFilename(category: string): string {
  return category === "agent" ? "AGENT.md" : "SKILL.md";
}

/** 受管标签的徽章配色：官方=金、社区=天蓝、其余=靛蓝。 */
export function labelBadgeClass(name: string): string {
  if (name === "官方") return "border-amber-200 bg-amber-50 text-amber-700";
  if (name === "社区") return "border-sky-200 bg-sky-50 text-sky-600";
  return "border-indigo-200 bg-indigo-50 text-indigo-600";
}

export interface SkillManifest {
  name: string;
  version: string;
  category: string;
  description: string;
  tags: string[];
  /** 受管标签名（多选，如「官方」「社区」）。须为后台已存在的标签。 */
  labels: string[];
  mcp_dependencies: string[];
  preferred_tools: string[];
}

export interface SkillInfo {
  owner: string;
  name: string;
  category: string;
  visibility: string;
  version: string;
  description: string;
  tags: string[];
  mcp_dependencies: string[];
  preferred_tools: string[];
  skill_md: string;
  archive_sha256: string;
  archive_size: number;
  labels?: string[];
  likes: number;
  favorites: number;
  downloads: number;
  liked: boolean;
  favorited: boolean;
  /** 已发布的全部版本号（新→旧）。仅详情接口填充，列表接口为空。 */
  versions?: string[];
  /** 上传/重发布时可见性被管理员上传策略改写成 private（请求要求 public 时）。 */
  visibility_forced_private?: boolean;
  /** 服务端的提示信息（如「已按策略存为私有」）。 */
  warnings?: string[];
  updated_at: string;
}

/** 技能的一个已发布版本副本（版本列表接口返回，新→旧）。 */
export interface SkillVersionInfo {
  version: string;
  /** 压缩体 sha256（空表示该版本为纯文本裸说明书包）。 */
  archive_sha256: string;
  archive_size: number;
  /** 该版本最近一次发布（含覆盖）时间。 */
  created_at: string;
}

/** 管理后台删除一个版本后的最新状态：新的最新版本号 + 剩余版本列表。 */
export interface SkillVersionDeleteResp {
  head: string;
  versions: SkillVersionInfo[];
}

/** 管理后台把某个版本设为最新版后的状态：新的最新版本号、切换前的版本号与版本列表。 */
export interface SkillVersionPromoteResp {
  head: string;
  /** 切换前的版本号（再次设为该版本即可撤销）。 */
  previous: string;
  versions: SkillVersionInfo[];
}

/** 点赞 / 收藏切换后的最新状态（计数 + 查看者标记）。 */
export interface ReactResp {
  likes: number;
  favorites: number;
  liked: boolean;
  favorited: boolean;
}

export type ReactKind = "like" | "favorite";

/** 当前用户收藏的全部资源（技能 + MCP）。 */
export interface FavoritesResp {
  skills: SkillInfo[];
  mcps: McpInfo[];
}

/** 当前登录用户的个人信息（个人主页展示）。 */
export interface WhoamiResp {
  username: string;
  user_id: number;
  /** 昵称（LDAP displayName / 网关同步而来）。空表示未设置，展示回退用户名。 */
  display_name: string;
  /** 认证来源：'local' 本地口令 / 'ldap' 目录账号。 */
  auth_source: string;
  created_at: string;
  groups: GroupBrief[];
  /** 名下资源统计。 */
  stats: { skills: number; mcps: number; favorites: number; secrets: number };
}

/** 「拖入压缩包创建技能」的服务端解析结果：清单 + 说明书 + 已落盘的归一化压缩体信息。 */
export interface SkillInspectResp {
  manifest: SkillManifest;
  skill_md: string;
  archive_sha256: string;
  archive_size: number;
  file_count: number;
}

export function humanSize(n: number): string {
  if (!n) return "—";
  const u = ["B", "KB", "MB", "GB"];
  let f = n;
  let i = 0;
  while (f >= 1024 && i < u.length - 1) {
    f /= 1024;
    i++;
  }
  return i === 0 ? `${n} B` : `${f.toFixed(1)} ${u[i]}`;
}

// --------------------------------------------------------------------------
// 管理后台（admin）
// --------------------------------------------------------------------------

export interface AdminStats {
  users: number;
  skills: number;
  skills_public: number;
  mcps: number;
  mcps_public: number;
  secrets: number;
  blobs: number;
  blobs_bytes: number;
  calls_total: number;
  calls_24h: number;
  calls_errors_24h: number;
  top_tools: { tool: string; count: number }[];
  recent_errors: { tool: string; caller: string; error: string; at: string }[];
  admin_enabled: boolean;
  generated_at: string;
}

export interface GroupBrief {
  id: number;
  name: string;
}

export interface AdminUser {
  id: number;
  username: string;
  groups: GroupBrief[];
  /** 认证来源：'local' 本地口令 / 'ldap' 目录影子账号。 */
  auth_source: string;
  created_at: string;
  skills: number;
  mcps: number;
  secrets: number;
}

/** 公开的认证能力探测（登录框据此调整注册文案）。 */
export interface AuthConfig {
  registration_enabled: boolean;
  ldap_enabled: boolean;
}

export interface LdapSettings {
  enabled: boolean;
  url: string;
  start_tls: boolean;
  no_tls_verify: boolean;
  bind_dn: string;
  /** 服务端只出脱敏空串；是否已设置看 bind_password_set。 */
  bind_password: string;
  bind_password_set?: boolean;
  user_base_dn: string;
  user_filter: string;
  username_attr: string;
  sync_base_dn: string;
}

export interface AuthSettings {
  registration_enabled: boolean;
  ldap: LdapSettings;
}

/** 资源上传策略。 */
export interface UploadSettings {
  /** 强制用户上传 / 重发布的资源仅自己可见（管理员修改可见性不受限）。 */
  force_private_uploads: boolean;
}

/** LDAP 配置增量：缺省字段保持不变；bind_password 传空串表示清除。 */
export interface AuthSettingsPatch {
  registration_enabled?: boolean;
  ldap?: Partial<LdapSettings>;
}

export interface LdapTestResp {
  ok: boolean;
  message: string;
}

export interface LdapSyncResp {
  total: number;
  created: string[];
  updated: string[];
  skipped: string[];
  failed: { username: string; error: string }[];
}

/** 分组管理员（局部管理员）的账号摘要。 */
export interface GroupAdminUser {
  id: number;
  username: string;
}

export interface AdminGroup {
  id: number;
  name: string;
  description: string;
  users: number;
  created_at: string;
  /** 该分组的局部管理员：凭自己的账号登录后台，管理本组成员资源的可见性。 */
  admins: GroupAdminUser[];
}

/** 分组管理员登录后看到的管辖分组。 */
export interface ManagedGroup {
  id: number;
  name: string;
  description: string;
  users: number;
}

export interface GroupAdminMe {
  username: string;
  groups: ManagedGroup[];
}

/** 分组管理员资源列表里的技能行。 */
export interface GroupAdminSkill {
  owner: string;
  name: string;
  category: string;
  visibility: string;
  group_visibility: string;
  version: string;
  description: string;
  tags: string[];
  archive_size: number;
  has_archive: boolean;
  updated_at: string;
}

export interface GroupAdminSkillDetail extends GroupAdminSkill {
  skill_md: string;
  mcp_dependencies: string[];
  preferred_tools: string[];
  versions: string[];
}

export interface GroupAdminMcp {
  owner: string;
  name: string;
  visibility: string;
  group_visibility: string;
  version: string;
  runtime: string;
  protocol: string;
  manifest: McpManifest;
  updated_at: string;
}

export interface AdminLabel {
  id: number;
  name: string;
  skills: number;
  mcps: number;
  created_at: string;
}

export interface AdminSkill {
  owner: string;
  name: string;
  category: string;
  visibility: string;
  group_visibility: string;
  version: string;
  description: string;
  tags: string[];
  skill_md: string;
  mcp_dependencies: string[];
  preferred_tools: string[];
  archive_size: number;
  has_archive: boolean;
  labels: GroupBrief[];
  likes: number;
  favorites: number;
  downloads: number;
  updated_at: string;
}

export interface AdminMcp {
  owner: string;
  name: string;
  visibility: string;
  group_visibility: string;
  version: string;
  runtime: string;
  protocol: string;
  manifest: McpManifest;
  labels: GroupBrief[];
  likes: number;
  favorites: number;
  updated_at: string;
}

/** 整户资源转移的结果：迁移条数 + 因重名跳过的资源。 */
export interface UserTransferResult {
  skills_moved: number;
  mcps_moved: number;
  skipped: string[];
}

/** 批量配置的结果：成功条数 + 逐条失败原因。 */
export interface BatchResult {
  updated: number;
  failed: { owner: string; name: string; error: string }[];
}

export interface CallLog {
  caller: string;
  caller_id: number | null;
  owner: string;
  mcp_name: string;
  tool: string;
  ok: boolean;
  error: string;
  result: string;
  ms: number;
  created_at: string;
}

/** 调用日志查询参数（全部可选）。 */
export interface CallsQuery {
  service?: string;
  tool?: string;
  caller?: string;
  /** 时间窗口（小时）；0 / 省略表示不限。 */
  window?: number;
  errors_only?: boolean;
  limit?: number;
  offset?: number;
}

/** 调用日志分页响应：命中总数 + 当前页 + 过滤下拉候选。 */
export interface CallsResp {
  total: number;
  rows: CallLog[];
  services: string[];
  tools: string[];
}

export interface ImportSummary {
  groups: number;
  users: number;
  mcps: number;
  skills: number;
  secrets: number;
  calls: number;
  blobs: number;
  skipped: string[];
}

/** group_visibility 取值：字符串 "all" 或分组 id 数组。 */
export type GroupVisibility = "all" | number[];

/** 把后端存储的 group_visibility 字符串解析为前端模型。 */
export function parseGroupVisibility(raw: string): GroupVisibility {
  const s = (raw ?? "").trim();
  if (s === "" || s === "all") return "all";
  try {
    const arr = JSON.parse(s);
    if (Array.isArray(arr)) return arr.filter((x) => typeof x === "number");
  } catch {
    /* fall through */
  }
  return "all";
}

/** 扫描清单里的 {VAR} 占位符（与服务端 required_vars 等价）。 */
export function requiredVars(m: McpManifest): string[] {
  const found: string[] = [];
  const scan = (s?: string) => {
    if (!s) return;
    const re = /\{([A-Za-z0-9_]+)\}/g;
    let mm: RegExpExecArray | null;
    while ((mm = re.exec(s))) if (!found.includes(mm[1])) found.push(mm[1]);
  };
  scan(m.url);
  scan(m.command);
  Object.values(m.env ?? {}).forEach(scan);
  Object.values(m.headers ?? {}).forEach(scan);
  return found;
}
