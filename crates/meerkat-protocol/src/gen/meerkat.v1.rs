/// 各操作当前是否可用。reason 不带时表示可用，否则是稳定原因码
/// （例如 resume_required、session_running）。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Capabilities {
    #[prost(bool, tag = "1")]
    pub images: bool,
    #[prost(string, optional, tag = "2")]
    pub image_reason: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bool, tag = "3")]
    pub send: bool,
    #[prost(bool, tag = "4")]
    pub resume: bool,
    #[prost(bool, tag = "5")]
    pub steer: bool,
    #[prost(bool, tag = "6")]
    pub enqueue: bool,
    #[prost(bool, tag = "7")]
    pub interrupt: bool,
    #[prost(bool, tag = "8")]
    pub approve: bool,
    #[prost(bool, tag = "9")]
    pub answer: bool,
    #[prost(bool, tag = "10")]
    pub fork: bool,
    #[prost(bool, tag = "11")]
    pub set_permission: bool,
    #[prost(bool, tag = "12")]
    pub set_model: bool,
    #[prost(bool, tag = "13")]
    pub set_effort: bool,
    #[prost(message, optional, tag = "14")]
    pub reasons: ::core::option::Option<Reasons>,
}
/// 各操作不可用的原因；不带表示可用。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Reasons {
    #[prost(string, optional, tag = "1")]
    pub send: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "2")]
    pub resume: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "3")]
    pub steer: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "4")]
    pub enqueue: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "5")]
    pub interrupt: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "6")]
    pub approve: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "7")]
    pub answer: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "8")]
    pub fork: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "9")]
    pub set_permission: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "10")]
    pub set_model: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "11")]
    pub set_effort: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct States {
    #[prost(bool, tag = "1")]
    pub running: bool,
    #[prost(bool, tag = "2")]
    pub queued: bool,
    #[prost(bool, tag = "3")]
    pub needs_approval: bool,
    #[prost(bool, tag = "4")]
    pub needs_input: bool,
    #[prost(bool, tag = "5")]
    pub read_only: bool,
    /// 这一轮开始的 unix 毫秒（Host 时钟）；未知时不带。
    #[prost(int64, optional, tag = "6")]
    pub running_since_ms: ::core::option::Option<i64>,
    /// 开始等待的 unix 毫秒（Host 时钟）；未知时不带。
    #[prost(int64, optional, tag = "7")]
    pub waiting_since_ms: ::core::option::Option<i64>,
    /// 会话被别的进程持有时，它在哪里打开。
    #[prost(enumeration = "Place", tag = "8")]
    pub held_in: i32,
    /// 这一轮已结束，后台命令（后台运行的 Bash、Monitor）仍在运行；running 为 true 时不带。
    /// 不影响 running 的语义：Fork 与能否发送仍只看这一轮。
    #[prost(bool, tag = "9")]
    pub background: bool,
}
/// Agent 正在等用户回答的一个问题（Claude AskUserQuestion、Codex requestUserInput）。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PendingQuestion {
    /// 简短的小标题；Agent 没给时为空。
    #[prost(string, tag = "1")]
    pub header: ::prost::alloc::string::String,
    /// 问题原文。
    #[prost(string, tag = "2")]
    pub question: ::prost::alloc::string::String,
    /// 可选的答案，按 Agent 的顺序；为空时要用户自己写答案。
    #[prost(message, repeated, tag = "3")]
    pub options: ::prost::alloc::vec::Vec<pending_question::Option>,
    /// 可以选多个选项。
    #[prost(bool, tag = "4")]
    pub multi_select: bool,
    /// 可以写选项以外的答案（Claude 总是可以，Codex 看 isOther）。
    #[prost(bool, tag = "5")]
    pub other: bool,
    /// 答案是密码之类，输入时遮蔽，也不回显（Codex isSecret）。
    #[prost(bool, tag = "6")]
    pub secret: bool,
}
/// Nested message and enum types in `PendingQuestion`.
pub mod pending_question {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Option {
        #[prost(string, tag = "1")]
        pub label: ::prost::alloc::string::String,
        /// 选项的说明；没有时为空。
        #[prost(string, tag = "2")]
        pub description: ::prost::alloc::string::String,
    }
}
/// 对一个 PendingQuestion 的回答。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct QuestionAnswer {
    /// 问题在 questions 中的位置。
    #[prost(uint32, tag = "1")]
    pub index: u32,
    /// 所选选项的 label，或自己写的答案，每条至多 16384 bytes；单选恰好一条，多选至少一条。
    #[prost(string, repeated, tag = "2")]
    pub answers: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
/// Agent 种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Provider {
    Unspecified = 0,
    Claude = 1,
    Codex = 2,
    Antigravity = 3,
}
impl Provider {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PROVIDER_UNSPECIFIED",
            Self::Claude => "PROVIDER_CLAUDE",
            Self::Codex => "PROVIDER_CODEX",
            Self::Antigravity => "PROVIDER_ANTIGRAVITY",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PROVIDER_UNSPECIFIED" => Some(Self::Unspecified),
            "PROVIDER_CLAUDE" => Some(Self::Claude),
            "PROVIDER_CODEX" => Some(Self::Codex),
            "PROVIDER_ANTIGRAVITY" => Some(Self::Antigravity),
            _ => None,
        }
    }
}
/// 消息的发言方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Role {
    Unspecified = 0,
    User = 1,
    Assistant = 2,
}
impl Role {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "ROLE_UNSPECIFIED",
            Self::User => "ROLE_USER",
            Self::Assistant => "ROLE_ASSISTANT",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "ROLE_UNSPECIFIED" => Some(Self::Unspecified),
            "ROLE_USER" => Some(Self::User),
            "ROLE_ASSISTANT" => Some(Self::Assistant),
            _ => None,
        }
    }
}
/// 别的进程持有的会话在哪里打开。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Place {
    /// 认不出，或没有被别处持有：Codex 的写锁不说持有者，Claude Code 也可能由编辑器或 SDK 启动。
    Unspecified = 0,
    /// Claude 桌面版：选中一个会话就会在后台接着运行它。
    ClaudeDesktop = 1,
    /// 终端里的 Claude Code。
    Terminal = 2,
}
impl Place {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PLACE_UNSPECIFIED",
            Self::ClaudeDesktop => "PLACE_CLAUDE_DESKTOP",
            Self::Terminal => "PLACE_TERMINAL",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PLACE_UNSPECIFIED" => Some(Self::Unspecified),
            "PLACE_CLAUDE_DESKTOP" => Some(Self::ClaudeDesktop),
            "PLACE_TERMINAL" => Some(Self::Terminal),
            _ => None,
        }
    }
}
/// 会话窗口里的一项。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Item {
    /// 在会话中的绝对位置（catalog detail 里消息与活动一起编号）。
    #[prost(uint64, tag = "1")]
    pub index: u64,
    #[prost(bool, tag = "2")]
    pub truncated: bool,
    /// 版本标记：客户端原样保存、在 Since.tags 里带回，不解析，也不自己计算。
    #[prost(string, tag = "3")]
    pub v: ::prost::alloc::string::String,
    #[prost(oneof = "item::Kind", tags = "10, 11, 12")]
    pub kind: ::core::option::Option<item::Kind>,
}
/// Nested message and enum types in `Item`.
pub mod item {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "10")]
        Message(super::Message),
        #[prost(message, tag = "11")]
        Activity(super::Activity),
        /// 只出现在增量回复的第一项：客户端最后一项的 text 接上它，v 换成这一项的。
        #[prost(message, tag = "12")]
        Append(super::Append),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Append {
    #[prost(string, tag = "1")]
    pub text: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Message {
    #[prost(enumeration = "Role", tag = "1")]
    pub role: i32,
    /// Agent 原文 Markdown，原样填入。
    #[prost(string, tag = "2")]
    pub text: ::prost::alloc::string::String,
    /// 这条消息带的图片，按在消息中的顺序。数据用 catalog image 请求按 id 取。
    #[prost(message, repeated, tag = "3")]
    pub images: ::prost::alloc::vec::Vec<ImageRef>,
    /// 结束一轮的回复可带，fork 请求原样传回。
    #[prost(string, optional, tag = "4")]
    pub fork_id: ::core::option::Option<::prost::alloc::string::String>,
    /// 本条 assistant 正文开始新一轮；steer 输入不会开始新一轮。
    #[prost(bool, tag = "5")]
    pub turn_start: bool,
    /// 本消息结束一轮回复；操作栏仅在此处显示。
    #[prost(bool, tag = "6")]
    pub turn_end: bool,
    /// 本轮总耗时；未知时不带。
    #[prost(uint64, optional, tag = "7")]
    pub duration_ms: ::core::option::Option<u64>,
    /// user 消息引用的前文回复片段（Codex 的 Response annotations），按序；text 里已去掉它们，
    /// 只剩用户的请求。之后的回复用 `:codex-annotation{index="N"}` 指第 N 项（从 1 起）。
    #[prost(message, repeated, tag = "8")]
    pub annotations: ::prost::alloc::vec::Vec<Annotation>,
    /// 结构化的附加内容；客户端不认识时只显示 text。
    #[prost(oneof = "message::Body", tags = "10, 11, 12, 13")]
    pub body: ::core::option::Option<message::Body>,
}
/// Nested message and enum types in `Message`.
pub mod message {
    /// 结构化的附加内容；客户端不认识时只显示 text。
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "10")]
        Questions(super::Questions),
        #[prost(message, tag = "11")]
        Answers(super::Answers),
        #[prost(message, tag = "12")]
        Review(super::Review),
        #[prost(message, tag = "13")]
        Notice(super::Notice),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ImageRef {
    /// 图片字节 SHA-256 前 8 字节的 base64url（无填充）。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    /// Host 无法显示的图（格式不支持或数据损坏）：只带 id。
    #[prost(bool, tag = "2")]
    pub unavailable: bool,
    /// image/png 或 image/jpeg。以下描述原图。
    #[prost(string, tag = "3")]
    pub media_type: ::prost::alloc::string::String,
    #[prost(uint64, tag = "4")]
    pub bytes: u64,
    #[prost(uint32, tag = "5")]
    pub width: u32,
    #[prost(uint32, tag = "6")]
    pub height: u32,
}
/// 用户在前文回复里选中的一段文字，可带批注。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Annotation {
    /// 选中的原文。
    #[prost(string, tag = "1")]
    pub text: ::prost::alloc::string::String,
    /// 用户对这段的批注；没写时不带。
    #[prost(string, optional, tag = "2")]
    pub comment: ::core::option::Option<::prost::alloc::string::String>,
}
/// Agent 问用户的问题（Codex request_user_input_async）。text 里也列着选项。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Questions {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "2")]
    pub items: ::prost::alloc::vec::Vec<questions::Item>,
}
/// Nested message and enum types in `Questions`.
pub mod questions {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Item {
        #[prost(string, tag = "1")]
        pub title: ::prost::alloc::string::String,
        /// 为空时要用户自己写答案。
        #[prost(string, repeated, tag = "2")]
        pub options: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    }
}
/// 回答 questions 的 user 消息，Host 已从 text 读出；text 仍是原文。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Answers {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<answers::Answer>,
}
/// Nested message and enum types in `Answers`.
pub mod answers {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Answer {
        /// 所答 questions 的 id；回复没写明时不带。
        #[prost(string, optional, tag = "1")]
        pub question_id: ::core::option::Option<::prost::alloc::string::String>,
        /// 所答问题在 Questions.items 中的位置；与 question_id 同时不带。
        #[prost(uint64, optional, tag = "2")]
        pub index: ::core::option::Option<u64>,
        /// 问题原文；没有 question_id 时按它对应 Questions.Item.title。
        #[prost(string, tag = "3")]
        pub question: ::prost::alloc::string::String,
        #[prost(string, tag = "4")]
        pub answer: ::prost::alloc::string::String,
    }
}
/// Codex「替我批准」时对一个操作的自动审阅，只在 Host 运行会话时可见。
/// 三个 enum 为 UNSPECIFIED 时（Codex 没说，或用了 Host 不认识的名字），原名仍在 Message.text 里。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Review {
    #[prost(enumeration = "ReviewStatus", tag = "1")]
    pub status: i32,
    #[prost(enumeration = "ReviewRisk", tag = "2")]
    pub risk: i32,
    #[prost(string, optional, tag = "3")]
    pub rationale: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "ReviewKind", tag = "4")]
    pub kind: i32,
    /// 单行描述的操作：命令、补丁改的文件、主机名。
    #[prost(string, tag = "5")]
    pub action: ::prost::alloc::string::String,
}
/// Claude Code 与 Codex 存成消息的标记，Host 已从 text 读出，text 仍是原文。
/// command、interrupted、task、output 在 user 消息上；warning 在 assistant 消息上，内容即 text。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Notice {
    #[prost(oneof = "notice::Kind", tags = "1, 2, 3, 4, 5, 6")]
    pub kind: ::core::option::Option<notice::Kind>,
}
/// Nested message and enum types in `Notice`.
pub mod notice {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Command {
        /// 斜杠命令（以 / 开头），或 shell 命令的 !。
        #[prost(string, tag = "1")]
        pub name: ::prost::alloc::string::String,
        /// 参数，合成一行；没有时为空。
        #[prost(string, tag = "2")]
        pub args: ::prost::alloc::string::String,
    }
    /// 用户中断了这一轮。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Interrupted {}
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Task {
        /// 后台任务的摘要，一行；没有时为空。
        #[prost(string, tag = "1")]
        pub summary: ::prost::alloc::string::String,
    }
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Output {
        /// 本地斜杠命令或 ! 命令回显的 stdout / stderr，合成一行；没有输出时为空。
        #[prost(string, tag = "1")]
        pub output: ::prost::alloc::string::String,
    }
    /// Codex 审阅 Agent 给用户的警告（guardianWarning）。
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Warning {}
    /// 本会话在 Claude 桌面版中开出的会话，在各自一轮结束时的回报。手机仍收到 Task（标题合成一行）。
    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct Sessions {
        #[prost(message, repeated, tag = "1")]
        pub reports: ::prost::alloc::vec::Vec<sessions::Report>,
    }
    /// Nested message and enum types in `Sessions`.
    pub mod sessions {
        #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
        pub struct Report {
            #[prost(string, tag = "1")]
            pub title: ::prost::alloc::string::String,
            /// 会话所在分支；未知时不带。
            #[prost(string, optional, tag = "2")]
            pub branch: ::core::option::Option<::prost::alloc::string::String>,
            /// 会话一轮结束时说的话；没说时为空。
            #[prost(string, tag = "3")]
            pub report: ::prost::alloc::string::String,
        }
    }
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Command(Command),
        #[prost(message, tag = "2")]
        Interrupted(Interrupted),
        #[prost(message, tag = "3")]
        Task(Task),
        #[prost(message, tag = "4")]
        Output(Output),
        #[prost(message, tag = "5")]
        Warning(Warning),
        #[prost(message, tag = "6")]
        Sessions(Sessions),
    }
}
/// 两条消息之间的工具活动。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Activity {
    #[prost(message, repeated, tag = "1")]
    pub steps: ::prost::alloc::vec::Vec<Step>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Step {
    /// 兜底：一句话说明这一步，客户端不认识 kind 时显示它。总是非空。
    #[prost(string, tag = "1")]
    pub summary: ::prost::alloc::string::String,
    #[prost(oneof = "step::Kind", tags = "10, 11, 12, 13")]
    pub kind: ::core::option::Option<step::Kind>,
}
/// Nested message and enum types in `Step`.
pub mod step {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "10")]
        File(super::FileChange),
        #[prost(message, tag = "11")]
        Command(super::Command),
        #[prost(message, tag = "12")]
        Subagent(super::Subagent),
        /// 还没有专门类型的工具调用。
        #[prost(message, tag = "13")]
        Tool(super::ToolCall),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct FileChange {
    #[prost(string, tag = "1")]
    pub path: ::prost::alloc::string::String,
    /// 重命名前的路径。
    #[prost(string, optional, tag = "2")]
    pub from: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "file_change::Change", tag = "3")]
    pub change: i32,
    #[prost(uint64, tag = "4")]
    pub added: u64,
    #[prost(uint64, tag = "5")]
    pub removed: u64,
    #[prost(message, repeated, tag = "6")]
    pub hunks: ::prost::alloc::vec::Vec<Hunk>,
    /// 每个文件最多保留 2000 行 hunk；added / removed 仍是完整计数。
    #[prost(bool, tag = "7")]
    pub truncated: bool,
}
/// Nested message and enum types in `FileChange`.
pub mod file_change {
    #[derive(
        Clone,
        Copy,
        Debug,
        PartialEq,
        Eq,
        Hash,
        PartialOrd,
        Ord,
        ::prost::Enumeration
    )]
    #[repr(i32)]
    pub enum Change {
        Unspecified = 0,
        Create = 1,
        Edit = 2,
        Delete = 3,
    }
    impl Change {
        /// String value of the enum field names used in the ProtoBuf definition.
        ///
        /// The values are not transformed in any way and thus are considered stable
        /// (if the ProtoBuf definition does not change) and safe for programmatic use.
        pub fn as_str_name(&self) -> &'static str {
            match self {
                Self::Unspecified => "CHANGE_UNSPECIFIED",
                Self::Create => "CHANGE_CREATE",
                Self::Edit => "CHANGE_EDIT",
                Self::Delete => "CHANGE_DELETE",
            }
        }
        /// Creates an enum from field names used in the ProtoBuf definition.
        pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
            match value {
                "CHANGE_UNSPECIFIED" => Some(Self::Unspecified),
                "CHANGE_CREATE" => Some(Self::Create),
                "CHANGE_EDIT" => Some(Self::Edit),
                "CHANGE_DELETE" => Some(Self::Delete),
                _ => None,
            }
        }
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Hunk {
    #[prost(uint64, tag = "1")]
    pub old_start: u64,
    #[prost(uint64, tag = "2")]
    pub new_start: u64,
    /// 以空格、+ 或 - 开头的行。
    #[prost(string, repeated, tag = "3")]
    pub lines: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Command {
    #[prost(string, tag = "1")]
    pub command: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "2")]
    pub description: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bool, tag = "3")]
    pub failed: bool,
}
/// Claude 子代理的最后已知状态；status 不保证代理当前仍活跃。未知指标不带。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Subagent {
    #[prost(string, tag = "1")]
    pub tool_use_id: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "2")]
    pub agent_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "3")]
    pub title: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "4")]
    pub agent_type: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bool, optional, tag = "5")]
    pub background: ::core::option::Option<bool>,
    #[prost(enumeration = "SubagentStatus", tag = "6")]
    pub status: i32,
    /// unix 毫秒，Host 的时钟。
    #[prost(int64, optional, tag = "7")]
    pub started_at_ms: ::core::option::Option<i64>,
    #[prost(uint64, optional, tag = "8")]
    pub duration_ms: ::core::option::Option<u64>,
    #[prost(uint64, optional, tag = "9")]
    pub total_tokens: ::core::option::Option<u64>,
    #[prost(uint64, optional, tag = "10")]
    pub tool_count: ::core::option::Option<u64>,
    #[prost(string, optional, tag = "11")]
    pub summary: ::core::option::Option<::prost::alloc::string::String>,
}
/// 通用的工具调用：只有名字与输入摘要。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ToolCall {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub input: ::prost::alloc::string::String,
}
/// 独立于消息分页及 since 的完整替换快照。最多 100 条；running 优先，其余由新到旧。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Subagents {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<Subagent>,
    /// 完整条目数。
    #[prost(uint64, tag = "2")]
    pub total: u64,
    /// 有遗漏。
    #[prost(bool, tag = "3")]
    pub truncated: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PlanStep {
    /// 空白已折叠，至多 200 字符。
    #[prost(string, tag = "1")]
    pub text: ::prost::alloc::string::String,
    /// 客户端不认识的值按 pending 显示。
    #[prost(enumeration = "PlanStatus", tag = "2")]
    pub status: i32,
}
/// Agent 维护的任务列表（Claude 的任务工具、Claude Desktop 与 Codex 的 update_plan），
/// 独立于消息分页及 since 的完整替换快照。Host 按显示规则算好：要显示时才有，
/// 否则不带；客户端画在最后一条消息下面。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Plan {
    /// 至多 50 步。
    #[prost(message, repeated, tag = "1")]
    pub steps: ::prost::alloc::vec::Vec<PlanStep>,
}
/// 增量读取时客户端持有的窗口。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Since {
    /// 其中第一项的绝对 index。
    #[prost(uint64, tag = "1")]
    pub start: u64,
    /// 各项收到时的 v，至多 100 个。
    #[prost(string, repeated, tag = "2")]
    pub tags: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    /// 最后一项 text 的 UTF-8 字节数（没有 text 为 0）。
    #[prost(uint64, tag = "3")]
    pub length: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ReviewStatus {
    Unspecified = 0,
    Reviewing = 1,
    Approved = 2,
    Denied = 3,
    TimedOut = 4,
    Aborted = 5,
}
impl ReviewStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "REVIEW_STATUS_UNSPECIFIED",
            Self::Reviewing => "REVIEW_STATUS_REVIEWING",
            Self::Approved => "REVIEW_STATUS_APPROVED",
            Self::Denied => "REVIEW_STATUS_DENIED",
            Self::TimedOut => "REVIEW_STATUS_TIMED_OUT",
            Self::Aborted => "REVIEW_STATUS_ABORTED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "REVIEW_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "REVIEW_STATUS_REVIEWING" => Some(Self::Reviewing),
            "REVIEW_STATUS_APPROVED" => Some(Self::Approved),
            "REVIEW_STATUS_DENIED" => Some(Self::Denied),
            "REVIEW_STATUS_TIMED_OUT" => Some(Self::TimedOut),
            "REVIEW_STATUS_ABORTED" => Some(Self::Aborted),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ReviewRisk {
    Unspecified = 0,
    Low = 1,
    Medium = 2,
    High = 3,
    Critical = 4,
}
impl ReviewRisk {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "REVIEW_RISK_UNSPECIFIED",
            Self::Low => "REVIEW_RISK_LOW",
            Self::Medium => "REVIEW_RISK_MEDIUM",
            Self::High => "REVIEW_RISK_HIGH",
            Self::Critical => "REVIEW_RISK_CRITICAL",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "REVIEW_RISK_UNSPECIFIED" => Some(Self::Unspecified),
            "REVIEW_RISK_LOW" => Some(Self::Low),
            "REVIEW_RISK_MEDIUM" => Some(Self::Medium),
            "REVIEW_RISK_HIGH" => Some(Self::High),
            "REVIEW_RISK_CRITICAL" => Some(Self::Critical),
            _ => None,
        }
    }
}
/// 被审阅的操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ReviewKind {
    Unspecified = 0,
    /// shell 命令，含 Codex 按 argv 执行的 execve。
    Command = 1,
    /// 写入运行中命令的 stdin。
    WriteStdin = 2,
    /// 改文件。
    ApplyPatch = 3,
    NetworkAccess = 4,
    McpToolCall = 5,
    /// 申请更多权限。
    RequestPermissions = 6,
}
impl ReviewKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "REVIEW_KIND_UNSPECIFIED",
            Self::Command => "REVIEW_KIND_COMMAND",
            Self::WriteStdin => "REVIEW_KIND_WRITE_STDIN",
            Self::ApplyPatch => "REVIEW_KIND_APPLY_PATCH",
            Self::NetworkAccess => "REVIEW_KIND_NETWORK_ACCESS",
            Self::McpToolCall => "REVIEW_KIND_MCP_TOOL_CALL",
            Self::RequestPermissions => "REVIEW_KIND_REQUEST_PERMISSIONS",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "REVIEW_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "REVIEW_KIND_COMMAND" => Some(Self::Command),
            "REVIEW_KIND_WRITE_STDIN" => Some(Self::WriteStdin),
            "REVIEW_KIND_APPLY_PATCH" => Some(Self::ApplyPatch),
            "REVIEW_KIND_NETWORK_ACCESS" => Some(Self::NetworkAccess),
            "REVIEW_KIND_MCP_TOOL_CALL" => Some(Self::McpToolCall),
            "REVIEW_KIND_REQUEST_PERMISSIONS" => Some(Self::RequestPermissions),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SubagentStatus {
    Unspecified = 0,
    Unknown = 1,
    Running = 2,
    Completed = 3,
    Failed = 4,
    Stopped = 5,
}
impl SubagentStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SUBAGENT_STATUS_UNSPECIFIED",
            Self::Unknown => "SUBAGENT_STATUS_UNKNOWN",
            Self::Running => "SUBAGENT_STATUS_RUNNING",
            Self::Completed => "SUBAGENT_STATUS_COMPLETED",
            Self::Failed => "SUBAGENT_STATUS_FAILED",
            Self::Stopped => "SUBAGENT_STATUS_STOPPED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SUBAGENT_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "SUBAGENT_STATUS_UNKNOWN" => Some(Self::Unknown),
            "SUBAGENT_STATUS_RUNNING" => Some(Self::Running),
            "SUBAGENT_STATUS_COMPLETED" => Some(Self::Completed),
            "SUBAGENT_STATUS_FAILED" => Some(Self::Failed),
            "SUBAGENT_STATUS_STOPPED" => Some(Self::Stopped),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PlanStatus {
    Unspecified = 0,
    Pending = 1,
    InProgress = 2,
    Completed = 3,
}
impl PlanStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PLAN_STATUS_UNSPECIFIED",
            Self::Pending => "PLAN_STATUS_PENDING",
            Self::InProgress => "PLAN_STATUS_IN_PROGRESS",
            Self::Completed => "PLAN_STATUS_COMPLETED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PLAN_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "PLAN_STATUS_PENDING" => Some(Self::Pending),
            "PLAN_STATUS_IN_PROGRESS" => Some(Self::InProgress),
            "PLAN_STATUS_COMPLETED" => Some(Self::Completed),
            _ => None,
        }
    }
}
/// Client-local visibility preference. An absent filter includes all sources.
/// Distinguishes Meerkat (always shown) from external official and third-party sources.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SessionSourceFilter {
    #[prost(bool, tag = "1")]
    pub hide_claude_official: bool,
    #[prost(bool, tag = "2")]
    pub hide_claude_third_party: bool,
    #[prost(bool, tag = "3")]
    pub hide_codex_official: bool,
    #[prost(bool, tag = "4")]
    pub hide_codex_third_party: bool,
    #[prost(bool, tag = "5")]
    pub hide_antigravity_official: bool,
    #[prost(bool, tag = "6")]
    pub hide_antigravity_third_party: bool,
}
/// Structured provenance of a session so clients can display, group, or badge
/// sources without re-inferring provider-specific metadata.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SessionSourceInfo {
    #[prost(enumeration = "SessionSourceCategory", tag = "1")]
    pub category: i32,
    /// Raw value recorded by the provider (e.g. Codex originator, Claude entrypoint,
    /// "meerkat", "antigravity-cli"); empty if absent in legacy history.
    #[prost(string, tag = "2")]
    pub raw_value: ::prost::alloc::string::String,
    /// Human-readable display label (e.g. "Meerkat", "Codex Desktop", "Codex CLI",
    /// "Tern", "Claude CLI", "Claude Desktop", "Antigravity CLI").
    #[prost(string, tag = "3")]
    pub display_name: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct CatalogRequest {
    #[prost(message, optional, tag = "6")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
    #[prost(oneof = "catalog_request::Kind", tags = "1, 2, 3, 4, 5")]
    pub kind: ::core::option::Option<catalog_request::Kind>,
}
/// Nested message and enum types in `CatalogRequest`.
pub mod catalog_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Projects(super::ProjectsRequest),
        #[prost(message, tag = "2")]
        ProjectSessions(super::ProjectSessionsRequest),
        #[prost(message, tag = "3")]
        Sessions(super::SessionsRequest),
        #[prost(message, tag = "4")]
        Detail(super::DetailRequest),
        #[prost(message, tag = "5")]
        Image(super::ImageRequest),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CatalogReply {
    #[prost(oneof = "catalog_reply::Kind", tags = "1, 2, 3, 4, 5")]
    pub kind: ::core::option::Option<catalog_reply::Kind>,
}
/// Nested message and enum types in `CatalogReply`.
pub mod catalog_reply {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Projects(super::ProjectsResult),
        #[prost(message, tag = "2")]
        ProjectSessions(super::ProjectSessionsResult),
        #[prost(message, tag = "3")]
        Sessions(super::SessionsResult),
        #[prost(message, tag = "4")]
        Detail(super::DetailResult),
        #[prost(message, tag = "5")]
        Image(super::ImageResult),
    }
}
/// 按项目分组的会话，每组带前 5 个。回复为 ProjectsResult。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ProjectsRequest {
    #[prost(uint64, tag = "1")]
    pub offset: u64,
    /// 1–100；不带时为 20。
    #[prost(uint32, optional, tag = "2")]
    pub limit: ::core::option::Option<u32>,
}
/// 一个项目的会话分页。回复为 ProjectSessionsResult。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ProjectSessionsRequest {
    /// ProjectsResult 中 Project 的 id；临时会话为 meerkat:temporary。
    #[prost(string, tag = "1")]
    pub project: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub offset: u64,
    /// 1–100；不带时为 5。
    #[prost(uint32, optional, tag = "3")]
    pub limit: ::core::option::Option<u32>,
}
/// 所有会话，按侧栏顺序。回复为 SessionsResult。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SessionsRequest {
    #[prost(uint64, tag = "1")]
    pub offset: u64,
    /// 1–100；不带时为 50。
    #[prost(uint32, optional, tag = "2")]
    pub limit: ::core::option::Option<u32>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Session {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    /// 会话的 opaque ID，客户端原样保存，不解析。
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub title: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub cwd: ::prost::alloc::string::String,
    /// unix 毫秒。
    #[prost(int64, tag = "5")]
    pub updated_ms: i64,
    #[prost(enumeration = "SessionKind", tag = "6")]
    pub kind: i32,
    #[prost(enumeration = "SessionStatus", tag = "7")]
    pub status: i32,
    #[prost(message, optional, tag = "8")]
    pub capabilities: ::core::option::Option<Capabilities>,
    #[prost(message, optional, tag = "9")]
    pub states: ::core::option::Option<States>,
    /// 所属项目；不属于任何项目时不带。
    #[prost(string, optional, tag = "10")]
    pub project_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "11")]
    pub project_name: ::core::option::Option<::prost::alloc::string::String>,
    /// 不属于 Meerkat 项目列表里的任何项目。
    #[prost(bool, tag = "12")]
    pub temporary: bool,
    #[prost(message, optional, tag = "13")]
    pub source: ::core::option::Option<SessionSourceInfo>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Project {
    /// project_sessions 用的 ID：项目目录，临时会话为 meerkat:temporary。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    /// Host 给出的显示名，已处理重名。
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    /// 项目目录；临时会话为空字符串。
    #[prost(string, tag = "3")]
    pub workspace: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", repeated, tag = "4")]
    pub agents: ::prost::alloc::vec::Vec<i32>,
    #[prost(bool, tag = "5")]
    pub temporary: bool,
    /// unix 毫秒；没有会话的项目为 0。
    #[prost(int64, tag = "6")]
    pub updated_ms: i64,
    /// 项目目录已不存在。
    #[prost(bool, tag = "7")]
    pub gone: bool,
    #[prost(uint64, tag = "8")]
    pub total: u64,
    /// 最新的至多 5 个。
    #[prost(message, repeated, tag = "9")]
    pub sessions: ::prost::alloc::vec::Vec<Session>,
    /// 下一页的 offset；没有更多时不带。
    #[prost(uint64, optional, tag = "10")]
    pub next: ::core::option::Option<u64>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ProjectsResult {
    #[prost(message, repeated, tag = "1")]
    pub projects: ::prost::alloc::vec::Vec<Project>,
    /// 下一页的 offset；没有更多时不带。
    #[prost(uint64, optional, tag = "2")]
    pub next: ::core::option::Option<u64>,
    /// Host 还在读历史列表。
    #[prost(bool, tag = "3")]
    pub loading: bool,
    /// 读取历史时的提示，例如部分记录读不到。
    #[prost(string, optional, tag = "4")]
    pub warning: ::core::option::Option<::prost::alloc::string::String>,
    /// Meerkat 的项目列表为空；这时所有会话都在临时会话组。
    #[prost(bool, tag = "5")]
    pub no_projects: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ProjectSessionsResult {
    #[prost(message, repeated, tag = "1")]
    pub sessions: ::prost::alloc::vec::Vec<Session>,
    #[prost(uint64, optional, tag = "2")]
    pub next: ::core::option::Option<u64>,
    #[prost(uint64, tag = "3")]
    pub total: u64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct SessionsResult {
    #[prost(message, repeated, tag = "1")]
    pub sessions: ::prost::alloc::vec::Vec<Session>,
    #[prost(uint64, optional, tag = "2")]
    pub next: ::core::option::Option<u64>,
    #[prost(uint64, tag = "3")]
    pub total: u64,
    #[prost(bool, tag = "4")]
    pub loading: bool,
    #[prost(string, optional, tag = "5")]
    pub warning: ::core::option::Option<::prost::alloc::string::String>,
}
/// 会话历史，从 before 往前读 limit 项。回复为 DetailResult。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DetailRequest {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    /// 上一页 DetailResult 的 before；不带时从最新读起。
    #[prost(uint64, optional, tag = "3")]
    pub before: ::core::option::Option<u64>,
    /// 1–100；不带时为 50。
    #[prost(uint32, optional, tag = "4")]
    pub limit: ::core::option::Option<u32>,
    /// 同时返回工具活动；这时 index 把消息与活动一起编号。iOS 始终带 true。
    #[prost(bool, tag = "5")]
    pub activity: bool,
    /// 客户端持有的最新一页；回复只带其后变化的。不能与 before 同用。
    #[prost(message, optional, tag = "6")]
    pub since: ::core::option::Option<Since>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DetailResult {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<Session>,
    /// 按时间升序；带 since 读时只有 messages_from 起的。
    #[prost(message, repeated, tag = "2")]
    pub messages: ::prost::alloc::vec::Vec<Item>,
    /// 这一页第一项的绝对 index。
    #[prost(uint64, tag = "3")]
    pub messages_start: u64,
    /// messages 第一项的绝对 index。等于 messages_start 时 messages 是整页；
    /// 否则客户端保留自己 index 小于它的条目，接上 messages。
    #[prost(uint64, tag = "4")]
    pub messages_from: u64,
    /// 还有更早的条目时，下一页请求带上它。
    #[prost(uint64, optional, tag = "5")]
    pub before: ::core::option::Option<u64>,
    /// 消息与活动条目合计。
    #[prost(uint64, tag = "6")]
    pub total: u64,
    /// 读取历史时的提示，例如部分记录读不到。
    #[prost(string, optional, tag = "7")]
    pub warning: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "8")]
    pub subagents: ::core::option::Option<Subagents>,
    /// Agent 的任务列表；不显示时不带。
    #[prost(message, optional, tag = "9")]
    pub plan: ::core::option::Option<Plan>,
}
/// 读历史图片的一块。从 offset 0 起，按回复的 next_offset 继续读到 complete。
/// 错误码 not_found、image_not_found、image_unavailable、invalid。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ImageRequest {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    /// 客户端看到这张图时所在消息的位置；Host 先看那里，找不到再按 image_id 搜整个会话。
    #[prost(uint64, tag = "3")]
    pub index: u64,
    #[prost(string, tag = "4")]
    pub image_id: ::prost::alloc::string::String,
    #[prost(enumeration = "ImageVariant", tag = "5")]
    pub variant: i32,
    /// 从这个字节起读，不能超过该版本的总字节数。
    #[prost(uint64, tag = "6")]
    pub offset: u64,
}
/// 图片某个版本的一块，每块数据不超过 262144 字节（256 KiB）。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ImageResult {
    #[prost(string, tag = "1")]
    pub image_id: ::prost::alloc::string::String,
    #[prost(enumeration = "ImageVariant", tag = "2")]
    pub variant: i32,
    /// 这个版本的类型；缩略图通常是 image/jpeg。
    #[prost(string, tag = "3")]
    pub media_type: ::prost::alloc::string::String,
    /// 这个版本的总字节数。
    #[prost(uint64, tag = "4")]
    pub bytes: u64,
    #[prost(uint32, tag = "5")]
    pub width: u32,
    #[prost(uint32, tag = "6")]
    pub height: u32,
    #[prost(uint64, tag = "7")]
    pub offset: u64,
    #[prost(uint64, tag = "8")]
    pub next_offset: u64,
    #[prost(bool, tag = "9")]
    pub complete: bool,
    /// 这一块的原始字节。
    #[prost(bytes = "vec", tag = "10")]
    pub data: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SessionSourceCategory {
    Unspecified = 0,
    Meerkat = 1,
    Official = 2,
    ThirdParty = 3,
}
impl SessionSourceCategory {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SESSION_SOURCE_CATEGORY_UNSPECIFIED",
            Self::Meerkat => "SESSION_SOURCE_CATEGORY_MEERKAT",
            Self::Official => "SESSION_SOURCE_CATEGORY_OFFICIAL",
            Self::ThirdParty => "SESSION_SOURCE_CATEGORY_THIRD_PARTY",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SESSION_SOURCE_CATEGORY_UNSPECIFIED" => Some(Self::Unspecified),
            "SESSION_SOURCE_CATEGORY_MEERKAT" => Some(Self::Meerkat),
            "SESSION_SOURCE_CATEGORY_OFFICIAL" => Some(Self::Official),
            "SESSION_SOURCE_CATEGORY_THIRD_PARTY" => Some(Self::ThirdParty),
            _ => None,
        }
    }
}
/// owned：Host 在跑；shared：Host 与别的客户端共用；external：别处在跑；history：已结束的历史。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SessionKind {
    Unspecified = 0,
    Owned = 1,
    Shared = 2,
    External = 3,
    History = 4,
}
impl SessionKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SESSION_KIND_UNSPECIFIED",
            Self::Owned => "SESSION_KIND_OWNED",
            Self::Shared => "SESSION_KIND_SHARED",
            Self::External => "SESSION_KIND_EXTERNAL",
            Self::History => "SESSION_KIND_HISTORY",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SESSION_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "SESSION_KIND_OWNED" => Some(Self::Owned),
            "SESSION_KIND_SHARED" => Some(Self::Shared),
            "SESSION_KIND_EXTERNAL" => Some(Self::External),
            "SESSION_KIND_HISTORY" => Some(Self::History),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SessionStatus {
    Unspecified = 0,
    Running = 1,
    NeedsInput = 2,
    ToReview = 3,
    Done = 4,
    Archived = 5,
    /// 只出现在会话快照：Host 未关联的历史会话。
    ReadOnly = 6,
}
impl SessionStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SESSION_STATUS_UNSPECIFIED",
            Self::Running => "SESSION_STATUS_RUNNING",
            Self::NeedsInput => "SESSION_STATUS_NEEDS_INPUT",
            Self::ToReview => "SESSION_STATUS_TO_REVIEW",
            Self::Done => "SESSION_STATUS_DONE",
            Self::Archived => "SESSION_STATUS_ARCHIVED",
            Self::ReadOnly => "SESSION_STATUS_READ_ONLY",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SESSION_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "SESSION_STATUS_RUNNING" => Some(Self::Running),
            "SESSION_STATUS_NEEDS_INPUT" => Some(Self::NeedsInput),
            "SESSION_STATUS_TO_REVIEW" => Some(Self::ToReview),
            "SESSION_STATUS_DONE" => Some(Self::Done),
            "SESSION_STATUS_ARCHIVED" => Some(Self::Archived),
            "SESSION_STATUS_READ_ONLY" => Some(Self::ReadOnly),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ImageVariant {
    Unspecified = 0,
    /// 长边不超过 1024 的缩略图（图本来就不大时是原图）。
    Thumbnail = 1,
    Original = 2,
}
impl ImageVariant {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "IMAGE_VARIANT_UNSPECIFIED",
            Self::Thumbnail => "IMAGE_VARIANT_THUMBNAIL",
            Self::Original => "IMAGE_VARIANT_ORIGINAL",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "IMAGE_VARIANT_UNSPECIFIED" => Some(Self::Unspecified),
            "IMAGE_VARIANT_THUMBNAIL" => Some(Self::Thumbnail),
            "IMAGE_VARIANT_ORIGINAL" => Some(Self::Original),
            _ => None,
        }
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ControlRequest {
    #[prost(
        oneof = "control_request::Kind",
        tags = "1, 2, 3, 4, 5, 6, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23"
    )]
    pub kind: ::core::option::Option<control_request::Kind>,
}
/// Nested message and enum types in `ControlRequest`.
pub mod control_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Options(super::Options),
        #[prost(message, tag = "2")]
        Attachment(super::AttachmentRequest),
        #[prost(message, tag = "3")]
        Conversation(super::Conversation),
        #[prost(message, tag = "4")]
        Message(super::MessageRequest),
        #[prost(message, tag = "5")]
        PendingDetail(super::PendingDetail),
        #[prost(message, tag = "6")]
        AccountUsage(super::AccountUsageRequest),
        /// 修改类请求，回复为 Receipt 或 Failure。
        #[prost(message, tag = "10")]
        Create(super::Create),
        #[prost(message, tag = "11")]
        Resume(super::Resume),
        #[prost(message, tag = "12")]
        Fork(super::Fork),
        #[prost(message, tag = "13")]
        Send(super::Send),
        #[prost(message, tag = "14")]
        Enqueue(super::Enqueue),
        #[prost(message, tag = "15")]
        CancelQueued(super::CancelQueued),
        #[prost(message, tag = "16")]
        ResumeQueue(super::ResumeQueue),
        #[prost(message, tag = "17")]
        Steer(super::Steer),
        #[prost(message, tag = "18")]
        EditQueued(super::EditQueued),
        #[prost(message, tag = "19")]
        Interrupt(super::Interrupt),
        #[prost(message, tag = "20")]
        Respond(super::Respond),
        #[prost(message, tag = "21")]
        SetPermission(super::SetPermission),
        #[prost(message, tag = "22")]
        SetModel(super::SetModel),
        #[prost(message, tag = "23")]
        SetEffort(super::SetEffort),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ControlReply {
    #[prost(oneof = "control_reply::Kind", tags = "1, 2, 3, 4, 5, 6, 9, 10")]
    pub kind: ::core::option::Option<control_reply::Kind>,
}
/// Nested message and enum types in `ControlReply`.
pub mod control_reply {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Options(super::OptionsResult),
        #[prost(message, tag = "2")]
        Attachment(super::AttachmentResult),
        #[prost(message, tag = "3")]
        Conversation(super::Snapshot),
        #[prost(message, tag = "4")]
        Message(super::MessageResult),
        #[prost(message, tag = "5")]
        PendingDetail(super::PendingDetailResult),
        #[prost(message, tag = "6")]
        AccountUsage(super::AccountUsageResult),
        #[prost(message, tag = "9")]
        Failure(super::Failure),
        #[prost(message, tag = "10")]
        Receipt(super::Receipt),
    }
}
/// 一次失败：稳定错误码，以及 Agent 或 Codex 自己的说明（有时才带，没有时为空）。
/// 客户端按 code 显示；不认识 code 时显示 message，没有 message 时显示 code。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Failure {
    #[prost(string, tag = "1")]
    pub code: ::prost::alloc::string::String,
    /// 修改类请求的失败（ControlReply.failure）目前总为空，客户端按 code 显示对应的文字。
    #[prost(string, tag = "2")]
    pub message: ::prost::alloc::string::String,
}
/// 各 Agent 在 Host 上当前登录账号的套餐用量，回复为 AccountUsageResult。由 Agent 自己用它的
/// 登录去取（Claude Code 的 get_usage、Codex app-server 的 account/rateLimits/read），Host 与
/// 手机都不接触凭据。Host 每个 Agent 共享一份结果（desktop 读的也是它）：没读过、上次读取已超过
/// 5 分钟，或 refresh 为真且没有读取在进行时，才启动一次读取；不要求 epoch。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct AccountUsageRequest {
    #[prost(bool, tag = "1")]
    pub refresh: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct AccountUsageResult {
    /// 每个 Agent 一项。
    #[prost(message, repeated, tag = "1")]
    pub agents: ::prost::alloc::vec::Vec<AgentAccountUsage>,
    /// 有 Agent 正在读取时，建议多久后再请求一次以取得结果；没有时为 0。
    #[prost(uint32, tag = "2")]
    pub poll_after_ms: u32,
}
/// READY 带 usage；FAILED 带 error，并保留上次读到的 usage（若有）；LOADING 读取期间也保留
/// 上次的 usage。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct AgentAccountUsage {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(enumeration = "AccountUsageState", tag = "2")]
    pub state: i32,
    #[prost(message, optional, tag = "3")]
    pub usage: ::core::option::Option<AccountUsage>,
    #[prost(message, optional, tag = "4")]
    pub error: ::core::option::Option<Failure>,
}
/// 套餐的一个额度窗口：已用比例与重置时间。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct UsageWindow {
    #[prost(enumeration = "UsageWindowKind", tag = "1")]
    pub kind: i32,
    /// 窗口只限某个模型或某项额度时的名称（Agent 给的，如 "Opus"、"Fable"），至多 128 bytes；
    /// 整个套餐的窗口为空。
    #[prost(string, tag = "2")]
    pub scope: ::prost::alloc::string::String,
    /// 0–100。
    #[prost(double, tag = "3")]
    pub used_percent: f64,
    /// Unix 秒；Agent 没说时缺省。
    #[prost(int64, optional, tag = "4")]
    pub resets_at: ::core::option::Option<i64>,
    /// 窗口长度（分钟），如 300、10080；未知为 0。
    #[prost(uint32, tag = "5")]
    pub duration_minutes: u32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct AccountUsage {
    /// Agent 给的套餐名（"pro"、"max"、"plus"），至多 64 bytes；没说时为空。
    #[prost(string, tag = "1")]
    pub plan: ::prost::alloc::string::String,
    /// false：当前登录方式没有套餐额度（API key、Bedrock、Vertex 等），windows 为空。
    #[prost(bool, tag = "2")]
    pub plan_limits: bool,
    /// 至多 16 个，按 Agent 给的顺序。
    #[prost(message, repeated, tag = "3")]
    pub windows: ::prost::alloc::vec::Vec<UsageWindow>,
    /// Host 读到它的时间，Unix 毫秒。
    #[prost(int64, tag = "4")]
    pub read_at_ms: i64,
}
/// 协议版本、能力、可用项目与 Agent，以及 epoch。回复为 OptionsResult。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Options {}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct OptionsResult {
    #[prost(uint32, tag = "1")]
    pub control_version: u32,
    #[prost(uint32, tag = "2")]
    pub approval_detail_version: u32,
    /// 有它时 conversation 快照带 permission，可用 set_permission 与 create.permission。
    #[prost(uint32, tag = "3")]
    pub permission_version: u32,
    /// 不带时 Host 不收图片。
    #[prost(message, optional, tag = "4")]
    pub attachments: ::core::option::Option<AttachmentCapabilities>,
    /// 前台查看运行中的会话时建议的查询间隔。
    #[prost(uint32, tag = "5")]
    pub poll_after_ms: u32,
    /// Host 本次运行的标识；修改类请求原样带上，Host 重启后旧值得到 host_restarted。
    #[prost(string, tag = "6")]
    pub epoch: ::prost::alloc::string::String,
    /// 可以 create 的项目，最多 100 个。
    #[prost(message, repeated, tag = "7")]
    pub projects: ::prost::alloc::vec::Vec<ComposerProject>,
    #[prost(message, repeated, tag = "8")]
    pub agents: ::prost::alloc::vec::Vec<Agent>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ComposerProject {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    /// 项目在 git 仓库里，可以在新 worktree 中创建会话。
    #[prost(bool, tag = "3")]
    pub git: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Agent {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    /// 这个 Agent 可选的模型，按显示顺序；Host 还没读到时不带（并开始读），稍后再请求 options。
    #[prost(message, optional, tag = "3")]
    pub models: ::core::option::Option<ModelOptions>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ModelOptions {
    /// 最多 64 个。
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<ModelOption>,
}
/// Agent 自己列出的一个模型：Claude 的 initialize models，Codex 的 model/list。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ModelOption {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    /// Agent 给的显示名（英文），至多 128 bytes。
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    /// 一行说明（英文），至多 256 bytes。
    #[prost(string, tag = "3")]
    pub description: ::prost::alloc::string::String,
    /// 这个模型可选的推理强度，按 Agent 的顺序，至多 16 档；不支持强度时为空。
    #[prost(string, repeated, tag = "4")]
    pub efforts: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    /// 不选模型时 Agent 用的那个。
    #[prost(bool, tag = "5")]
    pub default: bool,
}
/// options 中的 attachments：Host 收什么样的图片。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct AttachmentCapabilities {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(string, repeated, tag = "2")]
    pub media_types: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(uint64, tag = "3")]
    pub max_image_bytes: u64,
    /// 一次 send / enqueue 所有图片的总字节上限。
    #[prost(uint64, tag = "4")]
    pub max_message_bytes: u64,
    #[prost(uint32, tag = "5")]
    pub max_count: u32,
    /// 每段上传的字节上限。
    #[prost(uint64, tag = "6")]
    pub chunk_bytes: u64,
    #[prost(uint64, tag = "7")]
    pub expires_after_seconds: u64,
    #[prost(uint32, tag = "8")]
    pub max_dimension: u32,
    #[prost(uint64, tag = "9")]
    pub max_pixels: u64,
}
/// 图片暂存操作，只有上传它的设备能引用、删除。回复为 AttachmentResult。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct AttachmentRequest {
    /// OptionsResult.epoch。
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(oneof = "attachment_request::Kind", tags = "2, 3")]
    pub kind: ::core::option::Option<attachment_request::Kind>,
}
/// Nested message and enum types in `AttachmentRequest`.
pub mod attachment_request {
    /// 按顺序上传一段。upload_id 是设备内的上传幂等键；重复相同的段是安全的。
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Put {
        #[prost(string, tag = "1")]
        pub upload_id: ::prost::alloc::string::String,
        /// image/jpeg 或 image/png。
        #[prost(string, tag = "2")]
        pub media_type: ::prost::alloc::string::String,
        /// 整张图的字节数。
        #[prost(uint64, tag = "3")]
        pub bytes: u64,
        /// 整张图的 SHA-256，64 位小写十六进制。
        #[prost(string, tag = "4")]
        pub sha256: ::prost::alloc::string::String,
        #[prost(uint64, tag = "5")]
        pub offset: u64,
        /// 这一段的原始字节，至多 AttachmentCapabilities.chunk_bytes。
        #[prost(bytes = "vec", tag = "6")]
        pub chunk: ::prost::alloc::vec::Vec<u8>,
    }
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Delete {
        #[prost(string, tag = "1")]
        pub attachment_id: ::prost::alloc::string::String,
    }
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "2")]
        Put(Put),
        #[prost(message, tag = "3")]
        Delete(Delete),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct AttachmentResult {
    #[prost(oneof = "attachment_result::Kind", tags = "1, 2")]
    pub kind: ::core::option::Option<attachment_result::Kind>,
}
/// Nested message and enum types in `AttachmentResult`.
pub mod attachment_result {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Put {
        #[prost(string, tag = "1")]
        pub attachment_id: ::prost::alloc::string::String,
        /// 已收到的字节数，下一段从这里开始。
        #[prost(uint64, tag = "2")]
        pub next_offset: u64,
        /// 整张图已收齐并校验通过；此时带 attachment。
        #[prost(bool, tag = "3")]
        pub complete: bool,
        #[prost(message, optional, tag = "4")]
        pub attachment: ::core::option::Option<super::Photo>,
    }
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Delete {}
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "1")]
        Put(Put),
        #[prost(message, tag = "2")]
        Delete(Delete),
    }
}
/// 校验通过的图片的元数据，不含图片数据。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Photo {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub media_type: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub bytes: u64,
    #[prost(string, tag = "4")]
    pub sha256: ::prost::alloc::string::String,
    #[prost(uint32, tag = "5")]
    pub width: u32,
    #[prost(uint32, tag = "6")]
    pub height: u32,
}
/// 读一个会话的有界实时快照，不启动模型。回复为 Snapshot。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Conversation {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    /// 客户端持有的 messages；回复只带其后变化的。
    #[prost(message, optional, tag = "3")]
    pub since: ::core::option::Option<Since>,
}
/// 会话的有界实时快照。Host 管理的会话带全部字段；未关联的历史会话 messages 为空、
/// messages_source 为 CATALOG_DETAIL，正文用 catalog detail 读。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Snapshot {
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    /// Host 的目录修订号，用来避免重复绘制。
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, optional, tag = "3")]
    pub session: ::core::option::Option<snapshot::Session>,
    /// 最近至多 100 条，正文不裁剪；最新一条单独就超出大小上限时为空、truncated 为 true。
    /// 带 since 读时只有 messages_from 起的；第一项可能是 Append。
    #[prost(message, repeated, tag = "4")]
    pub messages: ::prost::alloc::vec::Vec<Item>,
    /// Host 管理的会话：消息窗口第一条的绝对 index。
    #[prost(uint64, optional, tag = "5")]
    pub messages_start: ::core::option::Option<u64>,
    /// messages 第一项的绝对 index。等于 messages_start 时 messages 是整个窗口；否则客户端保留
    /// 自己 index 在 [messages_start, messages_from) 的消息，接上 messages，窗口外的丢弃。
    #[prost(uint64, optional, tag = "6")]
    pub messages_from: ::core::option::Option<u64>,
    #[prost(message, optional, tag = "7")]
    pub subagents: ::core::option::Option<Subagents>,
    #[prost(enumeration = "MessagesSource", tag = "8")]
    pub messages_source: i32,
    /// messages 之前还有更早的消息。
    #[prost(bool, tag = "9")]
    pub truncated: bool,
    #[prost(bool, tag = "10")]
    pub running: bool,
    #[prost(string, optional, tag = "11")]
    pub notice: ::core::option::Option<::prost::alloc::string::String>,
    /// 这个会话上次为何失败；没有时不带。
    #[prost(message, optional, tag = "12")]
    pub execution_error: ::core::option::Option<Failure>,
    #[prost(message, optional, tag = "13")]
    pub capabilities: ::core::option::Option<Capabilities>,
    #[prost(message, optional, tag = "14")]
    pub states: ::core::option::Option<States>,
    /// 只读会话不带 permission、model、effort。
    #[prost(message, optional, tag = "15")]
    pub permission: ::core::option::Option<Permission>,
    #[prost(message, optional, tag = "16")]
    pub model: ::core::option::Option<Model>,
    #[prost(message, optional, tag = "17")]
    pub effort: ::core::option::Option<Effort>,
    /// 会话在（或等着）哪个 worktree；不在 worktree 里时不带。
    #[prost(message, optional, tag = "18")]
    pub worktree: ::core::option::Option<Worktree>,
    /// 至多 16 条：先是所有待发消息（含桌面的），按发出顺序，状态都是 QUEUED；
    /// 再是手机输入中已离开队列的记录，新的在前。
    #[prost(message, repeated, tag = "19")]
    pub queue: ::prost::alloc::vec::Vec<QueueItem>,
    /// queue 被裁到 16 条。
    #[prost(bool, tag = "20")]
    pub queue_truncated: bool,
    /// 队列暂停，等用户 resume_queue；引导（steer）不受暂停影响。
    #[prost(bool, tag = "21")]
    pub queue_paused: bool,
    /// 暂停的原因；未暂停时不带。code 为 stopped（用户停止了一轮），或 Agent 失败的稳定原因码。
    #[prost(message, optional, tag = "22")]
    pub queue_pause: ::core::option::Option<Failure>,
    /// 至多 4 条待处理的审批或问题。
    #[prost(message, repeated, tag = "23")]
    pub pending: ::prost::alloc::vec::Vec<Pending>,
    /// 最近 8 条审批的结果。
    #[prost(message, repeated, tag = "24")]
    pub approval_results: ::prost::alloc::vec::Vec<ApprovalResult>,
    /// Agent 在等审批或输入，但 Host 取不到具体请求，例如 provider_pending_unavailable。
    #[prost(string, optional, tag = "25")]
    pub pending_unavailable_reason: ::core::option::Option<
        ::prost::alloc::string::String,
    >,
    /// Agent 的任务列表，与 catalog detail 的 plan 相同；不显示时不带。
    #[prost(message, optional, tag = "26")]
    pub plan: ::core::option::Option<Plan>,
}
/// Nested message and enum types in `Snapshot`.
pub mod snapshot {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Session {
        #[prost(enumeration = "super::Provider", tag = "1")]
        pub provider: i32,
        #[prost(string, tag = "2")]
        pub session_id: ::prost::alloc::string::String,
        #[prost(string, tag = "3")]
        pub title: ::prost::alloc::string::String,
        #[prost(string, tag = "4")]
        pub cwd: ::prost::alloc::string::String,
        /// OWNED 或 HISTORY。
        #[prost(enumeration = "super::SessionKind", tag = "5")]
        pub kind: i32,
        /// RUNNING、NEEDS_INPUT、DONE 或 READ_ONLY。
        #[prost(enumeration = "super::SessionStatus", tag = "6")]
        pub status: i32,
        /// 最后更新的 unix 毫秒（Host 时钟），与会话列表这一行的 updated_ms 同一来源。
        #[prost(int64, tag = "7")]
        pub updated_ms: i64,
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct QueueItem {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    /// 待发条目裁剪到 4096 bytes，回执记录裁剪到 256 bytes。
    #[prost(string, tag = "2")]
    pub text: ::prost::alloc::string::String,
    /// text 被裁剪；手机对这样的条目不提供编辑。
    #[prost(bool, tag = "3")]
    pub text_truncated: bool,
    #[prost(uint32, tag = "4")]
    pub image_count: u32,
    #[prost(enumeration = "InputStatus", tag = "5")]
    pub status: i32,
    /// 待发条目上次被拒的原因，或 status 为 FAILED 时的原因；否则不带。
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Pending {
    /// opaque，不要解析或用下标代替。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(enumeration = "PendingKind", tag = "2")]
    pub kind: i32,
    /// Claude 请求按计划执行（ExitPlanMode）：仍是审批，计划正文在 detail.input.plan
    /// （过长时用 pending_detail 读）。不认识的客户端按普通审批处理。
    #[prost(bool, tag = "3")]
    pub plan: bool,
    /// 审批的显示文本，裁剪到约 1024 bytes。
    #[prost(string, tag = "4")]
    pub content: ::prost::alloc::string::String,
    /// content 被裁剪；批准（含 start_*）前须用 pending_detail 读完全文。
    #[prost(bool, tag = "5")]
    pub truncated: bool,
    /// Agent 的结构化审批（tool、input 等），JSON 对象的文本。超过 1500 bytes 时去掉 request；
    /// 仍超过时只留 tool 与 input 的 command/路径类首个字段、cwd、reason、description，各自裁剪，
    /// 被裁的以 … 结尾。完整 detail 用 pending_detail 读。没有时不带。
    #[prost(string, optional, tag = "6")]
    pub detail: ::core::option::Option<::prost::alloc::string::String>,
    /// 按顺序显示；问题为 \[ANSWER\]。
    #[prost(enumeration = "Operation", repeated, tag = "7")]
    pub operations: ::prost::alloc::vec::Vec<i32>,
    /// 不能在手机上处理的原因，稳定原因码；能处理时不带。
    #[prost(string, optional, tag = "8")]
    pub reason: ::core::option::Option<::prost::alloc::string::String>,
    /// 问题（kind 为 QUESTION）所问的问题，按 Agent 的顺序；审批为空。
    #[prost(message, repeated, tag = "9")]
    pub questions: ::prost::alloc::vec::Vec<PendingQuestion>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ApprovalResult {
    #[prost(string, tag = "1")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(enumeration = "ApprovalStatus", tag = "2")]
    pub status: i32,
    #[prost(string, optional, tag = "3")]
    pub error: ::core::option::Option<::prost::alloc::string::String>,
}
/// 会话的审批方式（permission_version 1）。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Permission {
    /// 正在使用的选项；未知或没有对应选项（如 Claude 的 dontAsk）时为 UNSPECIFIED。
    /// 尚未启动的 Codex 会话为 CONFIG。
    #[prost(enumeration = "PermissionId", tag = "1")]
    pub current: i32,
    /// 已选、尚未生效的选项：发送第一条消息前、Claude 切换途中、Codex 下一轮之前。没有时为 UNSPECIFIED。
    #[prost(enumeration = "PermissionId", tag = "2")]
    pub pending: i32,
    #[prost(enumeration = "Applies", tag = "3")]
    pub applies: i32,
    /// 按显示顺序。
    #[prost(message, repeated, tag = "4")]
    pub options: ::prost::alloc::vec::Vec<permission::Option>,
    /// 最近一次选择为何没有生效：policy_disallowed、config_unknown、permission_refused（message 为
    /// Agent 给的原因，英文）；再选一次时清除。
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
    /// current 为 UNSPECIFIED 时，Agent 报告的原生模式名（如 Claude 的 dontAsk、bypassPermissions），
    /// 原样显示；没有时不带。
    #[prost(string, optional, tag = "6")]
    pub native_mode: ::core::option::Option<::prost::alloc::string::String>,
}
/// Nested message and enum types in `Permission`.
pub mod permission {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
    pub struct Option {
        #[prost(enumeration = "super::PermissionId", tag = "1")]
        pub id: i32,
        #[prost(bool, tag = "2")]
        pub available: bool,
        /// 不可选时的原因码：policy_disallowed、config_unknown。
        #[prost(string, optional, tag = "3")]
        pub reason: ::core::option::Option<::prost::alloc::string::String>,
        /// 为 true 时客户端先请用户确认（完全访问）。
        #[prost(bool, tag = "4")]
        pub risk: bool,
    }
}
/// 会话使用的模型；可选的模型见 OptionsResult.agents\[\].models。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Model {
    /// 正在使用的选项 id；未知或没有对应选项时不带。
    #[prost(string, optional, tag = "1")]
    pub current: ::core::option::Option<::prost::alloc::string::String>,
    /// 要显示的名称：current 的 name，没有对应选项时为 Agent 报告的模型 id，未知时不带。
    #[prost(string, optional, tag = "2")]
    pub name: ::core::option::Option<::prost::alloc::string::String>,
    /// 已选、尚未生效的选项 id。
    #[prost(string, optional, tag = "3")]
    pub pending: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "Applies", tag = "4")]
    pub applies: i32,
    /// 最近一次选择为何没有生效（model_refused，message 为 Agent 给的原因）；再选一次时清除。
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
/// 会话的推理强度。档名为 Agent 自己的（low、medium、high、xhigh、max、ultra…）。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Effort {
    /// Agent 报告的当前档；未知、或模型不支持强度时不带。
    #[prost(string, optional, tag = "1")]
    pub current: ::core::option::Option<::prost::alloc::string::String>,
    /// 已选、尚未生效的档。
    #[prost(string, optional, tag = "2")]
    pub pending: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "Applies", tag = "3")]
    pub applies: i32,
    /// 可选的档，按 Agent 的顺序；为空时不显示强度。
    #[prost(string, repeated, tag = "4")]
    pub options: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    /// 最近一次选择为何没有生效（effort_refused）；再选一次时清除。
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
/// 创建失败是快照里的 error（worktree_failed，message 为 git 的原话），不是拒绝码。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Worktree {
    #[prost(enumeration = "WorktreeState", tag = "1")]
    pub state: i32,
    /// READY 时的分支（meerkat/<id>）。
    #[prost(string, optional, tag = "2")]
    pub branch: ::core::option::Option<::prost::alloc::string::String>,
    /// READY 时 worktree 的目录。
    #[prost(string, optional, tag = "3")]
    pub path: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "4")]
    pub error: ::core::option::Option<Failure>,
}
/// 按 message_id 查一条手机输入的状态，包括已滑出快照的。回复为 MessageResult。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct MessageRequest {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub message_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct MessageResult {
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, optional, tag = "3")]
    pub message: ::core::option::Option<message_result::Input>,
}
/// Nested message and enum types in `MessageResult`.
pub mod message_result {
    #[derive(Clone, PartialEq, ::prost::Message)]
    pub struct Input {
        #[prost(string, tag = "1")]
        pub id: ::prost::alloc::string::String,
        #[prost(message, repeated, tag = "2")]
        pub attachments: ::prost::alloc::vec::Vec<super::Photo>,
        #[prost(enumeration = "super::InputStatus", tag = "3")]
        pub status: i32,
        /// status 为 FAILED 时的原因；否则不带。
        #[prost(message, optional, tag = "4")]
        pub error: ::core::option::Option<super::Failure>,
    }
}
/// 分页读取审批全文（approval_detail_version 1）。第一页 offset 0 不带 review_token；
/// 之后带回同一 token 与上一页的 next_offset。回复为 PendingDetailResult。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PendingDetail {
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "2")]
    pub provider: i32,
    #[prost(string, tag = "3")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "5")]
    pub offset: u64,
    #[prost(string, optional, tag = "6")]
    pub review_token: ::core::option::Option<::prost::alloc::string::String>,
}
/// 全文是 JSON 文本 {"content":…,"detail":…}，按顺序拼接各页 chunk 后再解析；
/// offset 都是该文本的 UTF-8 byte offset。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PendingDetailResult {
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub review_token: ::prost::alloc::string::String,
    #[prost(uint64, tag = "4")]
    pub offset: u64,
    #[prost(uint64, tag = "5")]
    pub next_offset: u64,
    #[prost(uint64, tag = "6")]
    pub total_bytes: u64,
    #[prost(string, tag = "7")]
    pub chunk: ::prost::alloc::string::String,
    #[prost(bool, tag = "8")]
    pub complete: bool,
    /// complete 为 true 时才有内容，此前为空。
    #[prost(enumeration = "Operation", repeated, tag = "9")]
    pub operations: ::prost::alloc::vec::Vec<i32>,
}
/// 在项目里新建会话并发出第一条消息。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Create {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    /// OptionsResult.projects\[\].id。
    #[prost(string, tag = "3")]
    pub project: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "4")]
    pub provider: i32,
    #[prost(string, tag = "5")]
    pub text: ::prost::alloc::string::String,
    /// 开始时的审批方式，provider 的一个 Permission.Option.id；不带时按 Agent 自己的设置。
    #[prost(enumeration = "PermissionId", optional, tag = "6")]
    pub permission: ::core::option::Option<i32>,
    /// 开始时的模型，OptionsResult.agents\[\].models 的 id；不带时按 Agent 自己的设置。
    #[prost(string, optional, tag = "7")]
    pub model: ::core::option::Option<::prost::alloc::string::String>,
    /// 开始时的推理强度，所选模型（没有选时为 Agent 的默认模型）可用的一档；不带时按 Agent 自己的设置。
    #[prost(string, optional, tag = "8")]
    pub effort: ::core::option::Option<::prost::alloc::string::String>,
    /// 第一条消息带的图片（AttachmentResult.Put.attachment_id），同 Send。
    #[prost(string, repeated, tag = "9")]
    pub attachments: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    /// 在项目的新 git worktree 里运行；项目须在 git 仓库里（OptionsResult.projects\[\].git）。
    #[prost(bool, tag = "10")]
    pub worktree: bool,
}
/// 加入一个 Host 还没管理的历史会话，不运行任何东西。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Resume {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
}
/// 从 session_id 分出一个新会话，由 text 开始：保留到 fork_id 那条回复为止，不带时保留全部。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Fork {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "5")]
    pub fork_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, tag = "6")]
    pub text: ::prost::alloc::string::String,
}
/// 发出一条消息；会话尚未加入时先加入。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Send {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub text: ::prost::alloc::string::String,
    /// 已上传的图片（AttachmentResult.Put.attachment_id），只能是本设备上传的。
    #[prost(string, repeated, tag = "6")]
    pub attachments: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
/// 把一条消息排进会话的队列（与桌面共用），轮到时发出。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Enqueue {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub text: ::prost::alloc::string::String,
    #[prost(string, repeated, tag = "6")]
    pub attachments: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
/// 取消一条待发消息（包括桌面排的）。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct CancelQueued {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    /// QueueItem.id。
    #[prost(string, tag = "5")]
    pub queue_id: ::prost::alloc::string::String,
}
/// 恢复暂停的队列。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ResumeQueue {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
}
/// 把一条待发消息立刻交给 Agent：并入正在运行的一轮，否则作为下一轮。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Steer {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub queue_id: ::prost::alloc::string::String,
}
/// 改一条待发消息的文字；它的图片不变。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct EditQueued {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub queue_id: ::prost::alloc::string::String,
    #[prost(string, tag = "6")]
    pub text: ::prost::alloc::string::String,
}
/// 停止正在运行的一轮；队列随之暂停。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Interrupt {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
}
/// 处理一条审批或回答一个问题：operation 须是 Pending.operations 中的一项。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Respond {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(enumeration = "Operation", tag = "6")]
    pub operation: i32,
    /// 读完全文（pending_detail）时的 token；批准被裁剪的审批时必须带。
    #[prost(string, optional, tag = "7")]
    pub review_token: ::core::option::Option<::prost::alloc::string::String>,
    /// 对计划 REJECT 时：要改什么，Agent 据此重新规划，至多 16384 bytes。
    #[prost(string, optional, tag = "8")]
    pub feedback: ::core::option::Option<::prost::alloc::string::String>,
    /// 只与 ANSWER 同用：Pending.questions 中每题一条，按 index 对应。
    #[prost(message, repeated, tag = "9")]
    pub answers: ::prost::alloc::vec::Vec<QuestionAnswer>,
}
/// 会话今后的审批方式，Permission.options 里的一个 id。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SetPermission {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(enumeration = "PermissionId", tag = "5")]
    pub option: i32,
}
/// 会话今后的模型，OptionsResult.agents\[\].models 的 id。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SetModel {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub option: ::prost::alloc::string::String,
}
/// 会话今后的推理强度，Effort.options 中的一档。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SetEffort {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "Provider", tag = "3")]
    pub provider: i32,
    #[prost(string, tag = "4")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub option: ::prost::alloc::string::String,
}
/// 修改类请求被执行：执行后会话的快照。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Receipt {
    /// 被修改的会话（create、fork 为新会话）的快照，revision 为下面的 revision。
    #[prost(message, optional, tag = "1")]
    pub snapshot: ::core::option::Option<Snapshot>,
    #[prost(enumeration = "ReceiptResult", tag = "2")]
    pub result: i32,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    /// create、fork、send、enqueue：这条手机输入的 id，用 MessageRequest 查它的状态。
    #[prost(string, optional, tag = "4")]
    pub message_id: ::core::option::Option<::prost::alloc::string::String>,
    /// enqueue：它在队列里的 id（QueueItem.id），同 message_id。
    #[prost(string, optional, tag = "5")]
    pub queue_id: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum AccountUsageState {
    /// 尚未读取。
    Unspecified = 0,
    Loading = 1,
    Ready = 2,
    Failed = 3,
}
impl AccountUsageState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "ACCOUNT_USAGE_STATE_UNSPECIFIED",
            Self::Loading => "ACCOUNT_USAGE_STATE_LOADING",
            Self::Ready => "ACCOUNT_USAGE_STATE_READY",
            Self::Failed => "ACCOUNT_USAGE_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "ACCOUNT_USAGE_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "ACCOUNT_USAGE_STATE_LOADING" => Some(Self::Loading),
            "ACCOUNT_USAGE_STATE_READY" => Some(Self::Ready),
            "ACCOUNT_USAGE_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum UsageWindowKind {
    /// 其他长度，见 duration_minutes。
    Unspecified = 0,
    FiveHour = 1,
    Weekly = 2,
}
impl UsageWindowKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "USAGE_WINDOW_KIND_UNSPECIFIED",
            Self::FiveHour => "USAGE_WINDOW_KIND_FIVE_HOUR",
            Self::Weekly => "USAGE_WINDOW_KIND_WEEKLY",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "USAGE_WINDOW_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "USAGE_WINDOW_KIND_FIVE_HOUR" => Some(Self::FiveHour),
            "USAGE_WINDOW_KIND_WEEKLY" => Some(Self::Weekly),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum MessagesSource {
    Unspecified = 0,
    /// 消息在 Snapshot.messages 里。
    Snapshot = 1,
    /// Host 未关联的历史会话：messages 为空，正文用 catalog detail 读。
    CatalogDetail = 2,
}
impl MessagesSource {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "MESSAGES_SOURCE_UNSPECIFIED",
            Self::Snapshot => "MESSAGES_SOURCE_SNAPSHOT",
            Self::CatalogDetail => "MESSAGES_SOURCE_CATALOG_DETAIL",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "MESSAGES_SOURCE_UNSPECIFIED" => Some(Self::Unspecified),
            "MESSAGES_SOURCE_SNAPSHOT" => Some(Self::Snapshot),
            "MESSAGES_SOURCE_CATALOG_DETAIL" => Some(Self::CatalogDetail),
            _ => None,
        }
    }
}
/// 手机输入的状态：queued → accepted → sent → completed / interrupted / failed；
/// 未发出就取消为 cancelled。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum InputStatus {
    Unspecified = 0,
    Queued = 1,
    Accepted = 2,
    Sent = 3,
    Completed = 4,
    Interrupted = 5,
    Failed = 6,
    Cancelled = 7,
}
impl InputStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "INPUT_STATUS_UNSPECIFIED",
            Self::Queued => "INPUT_STATUS_QUEUED",
            Self::Accepted => "INPUT_STATUS_ACCEPTED",
            Self::Sent => "INPUT_STATUS_SENT",
            Self::Completed => "INPUT_STATUS_COMPLETED",
            Self::Interrupted => "INPUT_STATUS_INTERRUPTED",
            Self::Failed => "INPUT_STATUS_FAILED",
            Self::Cancelled => "INPUT_STATUS_CANCELLED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "INPUT_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "INPUT_STATUS_QUEUED" => Some(Self::Queued),
            "INPUT_STATUS_ACCEPTED" => Some(Self::Accepted),
            "INPUT_STATUS_SENT" => Some(Self::Sent),
            "INPUT_STATUS_COMPLETED" => Some(Self::Completed),
            "INPUT_STATUS_INTERRUPTED" => Some(Self::Interrupted),
            "INPUT_STATUS_FAILED" => Some(Self::Failed),
            "INPUT_STATUS_CANCELLED" => Some(Self::Cancelled),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PendingKind {
    Unspecified = 0,
    Approval = 1,
    Question = 2,
}
impl PendingKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PENDING_KIND_UNSPECIFIED",
            Self::Approval => "PENDING_KIND_APPROVAL",
            Self::Question => "PENDING_KIND_QUESTION",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PENDING_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "PENDING_KIND_APPROVAL" => Some(Self::Approval),
            "PENDING_KIND_QUESTION" => Some(Self::Question),
            _ => None,
        }
    }
}
/// APPROVE / REJECT 适用于所有审批。计划（Pending.plan）另有 START_AUTO、START_ACCEPT_EDITS、
/// START：批准并改用自动模式、自动接受编辑、逐项审批；APPROVE 是批准并回到规划前的模式。
/// ANSWER 只用于问题：带上 Respond.answers 回答 Pending.questions。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Operation {
    Unspecified = 0,
    Approve = 1,
    Reject = 2,
    StartAuto = 3,
    StartAcceptEdits = 4,
    Start = 5,
    Answer = 6,
}
impl Operation {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "OPERATION_UNSPECIFIED",
            Self::Approve => "OPERATION_APPROVE",
            Self::Reject => "OPERATION_REJECT",
            Self::StartAuto => "OPERATION_START_AUTO",
            Self::StartAcceptEdits => "OPERATION_START_ACCEPT_EDITS",
            Self::Start => "OPERATION_START",
            Self::Answer => "OPERATION_ANSWER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "OPERATION_UNSPECIFIED" => Some(Self::Unspecified),
            "OPERATION_APPROVE" => Some(Self::Approve),
            "OPERATION_REJECT" => Some(Self::Reject),
            "OPERATION_START_AUTO" => Some(Self::StartAuto),
            "OPERATION_START_ACCEPT_EDITS" => Some(Self::StartAcceptEdits),
            "OPERATION_START" => Some(Self::Start),
            "OPERATION_ANSWER" => Some(Self::Answer),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ApprovalStatus {
    Unspecified = 0,
    Resolved = 1,
    Failed = 2,
}
impl ApprovalStatus {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "APPROVAL_STATUS_UNSPECIFIED",
            Self::Resolved => "APPROVAL_STATUS_RESOLVED",
            Self::Failed => "APPROVAL_STATUS_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "APPROVAL_STATUS_UNSPECIFIED" => Some(Self::Unspecified),
            "APPROVAL_STATUS_RESOLVED" => Some(Self::Resolved),
            "APPROVAL_STATUS_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
/// Claude：DEFAULT（手动）、ACCEPT_EDITS、PLAN、AUTO；Codex：ASK（请求批准）、
/// AUTO_REVIEW（替我批准）、FULL_ACCESS（完全访问）、CONFIG（自定义 config.toml）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PermissionId {
    Unspecified = 0,
    Default = 1,
    AcceptEdits = 2,
    Plan = 3,
    Auto = 4,
    Ask = 5,
    AutoReview = 6,
    FullAccess = 7,
    Config = 8,
}
impl PermissionId {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PERMISSION_ID_UNSPECIFIED",
            Self::Default => "PERMISSION_ID_DEFAULT",
            Self::AcceptEdits => "PERMISSION_ID_ACCEPT_EDITS",
            Self::Plan => "PERMISSION_ID_PLAN",
            Self::Auto => "PERMISSION_ID_AUTO",
            Self::Ask => "PERMISSION_ID_ASK",
            Self::AutoReview => "PERMISSION_ID_AUTO_REVIEW",
            Self::FullAccess => "PERMISSION_ID_FULL_ACCESS",
            Self::Config => "PERMISSION_ID_CONFIG",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PERMISSION_ID_UNSPECIFIED" => Some(Self::Unspecified),
            "PERMISSION_ID_DEFAULT" => Some(Self::Default),
            "PERMISSION_ID_ACCEPT_EDITS" => Some(Self::AcceptEdits),
            "PERMISSION_ID_PLAN" => Some(Self::Plan),
            "PERMISSION_ID_AUTO" => Some(Self::Auto),
            "PERMISSION_ID_ASK" => Some(Self::Ask),
            "PERMISSION_ID_AUTO_REVIEW" => Some(Self::AutoReview),
            "PERMISSION_ID_FULL_ACCESS" => Some(Self::FullAccess),
            "PERMISSION_ID_CONFIG" => Some(Self::Config),
            _ => None,
        }
    }
}
/// 现在选择何时生效：NOW（Claude，或尚未启动的会话随启动），NEXT_TURN（已启动的 Codex，随下一条消息）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Applies {
    Unspecified = 0,
    Now = 1,
    NextTurn = 2,
}
impl Applies {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "APPLIES_UNSPECIFIED",
            Self::Now => "APPLIES_NOW",
            Self::NextTurn => "APPLIES_NEXT_TURN",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "APPLIES_UNSPECIFIED" => Some(Self::Unspecified),
            "APPLIES_NOW" => Some(Self::Now),
            "APPLIES_NEXT_TURN" => Some(Self::NextTurn),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum WorktreeState {
    Unspecified = 0,
    /// 第一条消息等着它建好，回执保持 accepted，期间发送返回 session_busy。
    Creating = 1,
    Ready = 2,
    Failed = 3,
}
impl WorktreeState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "WORKTREE_STATE_UNSPECIFIED",
            Self::Creating => "WORKTREE_STATE_CREATING",
            Self::Ready => "WORKTREE_STATE_READY",
            Self::Failed => "WORKTREE_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "WORKTREE_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "WORKTREE_STATE_CREATING" => Some(Self::Creating),
            "WORKTREE_STATE_READY" => Some(Self::Ready),
            "WORKTREE_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ReceiptResult {
    Unspecified = 0,
    /// 已执行。
    Accepted = 1,
    /// 消息在会话的队列里等着。
    Queued = 2,
}
impl ReceiptResult {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "RECEIPT_RESULT_UNSPECIFIED",
            Self::Accepted => "RECEIPT_RESULT_ACCEPTED",
            Self::Queued => "RECEIPT_RESULT_QUEUED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "RECEIPT_RESULT_UNSPECIFIED" => Some(Self::Unspecified),
            "RECEIPT_RESULT_ACCEPTED" => Some(Self::Accepted),
            "RECEIPT_RESULT_QUEUED" => Some(Self::Queued),
            _ => None,
        }
    }
}
/// 服务身份与本次进程运行分开；机器名与 endpoint 都不作为 Host ID。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct HostIdentity {
    #[prost(string, tag = "1")]
    pub host_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(uint32, tag = "3")]
    pub protocol_revision: u32,
    #[prost(string, tag = "4")]
    pub service_version: ::prost::alloc::string::String,
    /// 本次运行的进程号，与 epoch 一样随重启改变；仅供显示与排查，不作为身份。
    #[prost(uint32, optional, tag = "5")]
    pub process_id: ::core::option::Option<u32>,
    /// 运行 Host 的操作系统及其版本，仅供显示（如 "macOS" / "26.1"、"Ubuntu" / "24.04"、
    /// "Windows" / "11 24H2"）；读不到时缺省，客户端不据此判断能力。
    #[prost(string, optional, tag = "6")]
    pub os_name: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "7")]
    pub os_version: ::core::option::Option<::prost::alloc::string::String>,
    /// Host 自己的配置目录，供客户端显示与“拷贝路径”，不承诺文件格式。
    #[prost(string, optional, tag = "8")]
    pub config_dir: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ServiceCapabilities {
    /// Host 支持完整桌面投影。
    #[prost(bool, tag = "1")]
    pub desktop: bool,
    /// 本连接拥有并且 Host 支持管理能力；不是客户端自报的权限。
    #[prost(bool, tag = "2")]
    pub management: bool,
    /// Read-only GitHub workspace operations on this Host.
    #[prost(bool, tag = "3")]
    pub github: bool,
    /// Supports the github_repo_refresh workspace operation.
    #[prost(bool, tag = "4")]
    pub github_icon_refresh: bool,
    /// Supports on-demand Host process and machine resource metrics for desktop clients.
    #[prost(bool, tag = "5")]
    pub host_metrics: bool,
}
/// 已认证连接的协议协商；不能替代认证。尚未接入当前 /v1 消息信封。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ServiceHello {
    #[prost(string, tag = "1")]
    pub request_id: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub protocol_revision: u32,
    #[prost(enumeration = "ClientProfile", tag = "3")]
    pub profile: i32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct RelayQadPort {
    #[prost(string, tag = "1")]
    pub relay_url: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub udp_port: u32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct RelayQadConfig {
    #[prost(message, repeated, tag = "1")]
    pub ports: ::prost::alloc::vec::Vec<RelayQadPort>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ManagedConnection {
    #[prost(string, tag = "1")]
    pub control_origin: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub deployment_id: ::prost::alloc::string::String,
    #[prost(string, repeated, tag = "3")]
    pub relay_urls: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(bool, tag = "4")]
    pub relay_ready: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ServiceWelcome {
    #[prost(string, tag = "1")]
    pub request_id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(enumeration = "ClientProfile", tag = "3")]
    pub profile: i32,
    #[prost(enumeration = "DeviceRole", tag = "4")]
    pub role: i32,
    #[prost(message, optional, tag = "5")]
    pub capabilities: ::core::option::Option<ServiceCapabilities>,
    /// Friendly machine name for authenticated mobile clients, never an identity.
    #[prost(string, optional, tag = "6")]
    pub host_name: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "7")]
    pub relay_qad: ::core::option::Option<RelayQadConfig>,
    #[prost(message, optional, tag = "8")]
    pub managed_connection: ::core::option::Option<ManagedConnection>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SettingsUpdateResult {
    #[prost(uint64, tag = "1")]
    pub revision: u64,
    #[prost(enumeration = "SettingsDisposition", tag = "2")]
    pub disposition: i32,
    #[prost(string, repeated, tag = "3")]
    pub pending_fields: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ClientProfile {
    Unspecified = 0,
    Mobile = 1,
    Desktop = 2,
}
impl ClientProfile {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "CLIENT_PROFILE_UNSPECIFIED",
            Self::Mobile => "CLIENT_PROFILE_MOBILE",
            Self::Desktop => "CLIENT_PROFILE_DESKTOP",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "CLIENT_PROFILE_UNSPECIFIED" => Some(Self::Unspecified),
            "CLIENT_PROFILE_MOBILE" => Some(Self::Mobile),
            "CLIENT_PROFILE_DESKTOP" => Some(Self::Desktop),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DeviceRole {
    Unspecified = 0,
    Controller = 1,
    Owner = 2,
}
impl DeviceRole {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DEVICE_ROLE_UNSPECIFIED",
            Self::Controller => "DEVICE_ROLE_CONTROLLER",
            Self::Owner => "DEVICE_ROLE_OWNER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DEVICE_ROLE_UNSPECIFIED" => Some(Self::Unspecified),
            "DEVICE_ROLE_CONTROLLER" => Some(Self::Controller),
            "DEVICE_ROLE_OWNER" => Some(Self::Owner),
            _ => None,
        }
    }
}
/// 保存成功与配置生效是不同事实；保存失败应返回业务错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SettingsDisposition {
    Unspecified = 0,
    Applied = 1,
    RestartRequired = 2,
}
impl SettingsDisposition {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SETTINGS_DISPOSITION_UNSPECIFIED",
            Self::Applied => "SETTINGS_DISPOSITION_APPLIED",
            Self::RestartRequired => "SETTINGS_DISPOSITION_RESTART_REQUIRED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SETTINGS_DISPOSITION_UNSPECIFIED" => Some(Self::Unspecified),
            "SETTINGS_DISPOSITION_APPLIED" => Some(Self::Applied),
            "SETTINGS_DISPOSITION_RESTART_REQUIRED" => Some(Self::RestartRequired),
            _ => None,
        }
    }
}
/// 服务分配的 opaque 会话地址，可在 Harness 尚未返回 native ID 时使用。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SessionAddress {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
}
/// 没有 path 表示恢复自动探测，不是“这次没有修改这个 provider”。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct RuntimePath {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, optional, tag = "2")]
    pub path: ::core::option::Option<::prost::alloc::string::String>,
}
/// Explicit UDP configuration, independent of the legacy TCP listener port.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerDirectAddress {
    #[prost(string, tag = "1")]
    pub host: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub port: u32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct PeerConnectivitySettings {
    #[prost(string, tag = "1")]
    pub bind_address: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "2")]
    pub advertised_addresses: ::prost::alloc::vec::Vec<PeerDirectAddress>,
    #[prost(string, repeated, tag = "3")]
    pub relay_urls: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(bool, tag = "4")]
    pub automatic_port_mapping: bool,
    #[prost(message, optional, tag = "5")]
    pub relay_qad: ::core::option::Option<RelayQadConfig>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostSettings {
    #[prost(enumeration = "Provider", tag = "1")]
    pub default_provider: i32,
    #[prost(message, repeated, tag = "2")]
    pub runtime_paths: ::prost::alloc::vec::Vec<RuntimePath>,
    #[prost(bool, tag = "3")]
    pub remote_enabled: bool,
    #[prost(bool, tag = "4")]
    pub hide_claude_imports: bool,
    #[prost(message, optional, tag = "5")]
    pub peer_connectivity: ::core::option::Option<PeerConnectivitySettings>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostSettingsPatch {
    #[prost(enumeration = "Provider", optional, tag = "1")]
    pub default_provider: ::core::option::Option<i32>,
    #[prost(message, repeated, tag = "2")]
    pub runtime_paths: ::prost::alloc::vec::Vec<RuntimePath>,
    #[prost(bool, optional, tag = "3")]
    pub remote_enabled: ::core::option::Option<bool>,
    #[prost(bool, optional, tag = "4")]
    pub hide_claude_imports: ::core::option::Option<bool>,
    /// Presence replaces the complete peer configuration; absence leaves it unchanged.
    #[prost(message, optional, tag = "5")]
    pub peer_connectivity: ::core::option::Option<PeerConnectivitySettings>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostSettingsSnapshot {
    #[prost(uint64, tag = "1")]
    pub revision: u64,
    #[prost(message, optional, tag = "2")]
    pub effective: ::core::option::Option<HostSettings>,
    /// 只有确有未生效修改时提供；不与 effective 混用。
    #[prost(message, optional, tag = "3")]
    pub pending: ::core::option::Option<HostSettings>,
    #[prost(message, optional, tag = "4")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopRequest {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    /// 服务业务修改必须提供；读取与连接查看状态不要求。
    #[prost(string, optional, tag = "2")]
    pub epoch: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(
        oneof = "desktop_request::Operation",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 21, 22, 23, 24, 25, 26, 27, 30, 31, 32, 33, 34, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57"
    )]
    pub operation: ::core::option::Option<desktop_request::Operation>,
}
/// Nested message and enum types in `DesktopRequest`.
pub mod desktop_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "10")]
        ReadSettings(super::DesktopReadSettings),
        #[prost(message, tag = "11")]
        UpdateSettings(super::DesktopUpdateSettings),
        #[prost(message, tag = "12")]
        SelectView(super::DesktopSelectView),
        #[prost(message, tag = "13")]
        ReadConversation(super::DesktopReadConversation),
        #[prost(message, tag = "14")]
        ReadSnapshot(super::DesktopReadSnapshot),
        #[prost(message, tag = "15")]
        ReadToolOutput(super::DesktopReadToolOutput),
        #[prost(message, tag = "16")]
        ReadPendingDetail(super::DesktopReadPendingDetail),
        #[prost(message, tag = "17")]
        ReadImage(super::DesktopReadImage),
        #[prost(message, tag = "18")]
        ReadQueue(super::DesktopReadQueue),
        #[prost(message, tag = "20")]
        SubmitInput(super::DesktopSubmitInput),
        #[prost(message, tag = "21")]
        Interrupt(super::DesktopInterrupt),
        #[prost(message, tag = "22")]
        RespondChoice(super::DesktopRespondChoice),
        #[prost(message, tag = "23")]
        RespondAnswers(super::DesktopRespondAnswers),
        #[prost(message, tag = "24")]
        EditQueued(super::DesktopEditQueued),
        #[prost(message, tag = "25")]
        CancelQueued(super::DesktopCancelQueued),
        #[prost(message, tag = "26")]
        SteerQueued(super::DesktopSteerQueued),
        #[prost(message, tag = "27")]
        ResumeQueue(super::DesktopResumeQueue),
        #[prost(message, tag = "30")]
        ReadSessionConfiguration(super::DesktopReadSessionConfiguration),
        #[prost(message, tag = "31")]
        ReadModelOptions(super::DesktopReadModelOptions),
        #[prost(message, tag = "32")]
        SetPermission(super::DesktopSetPermission),
        #[prost(message, tag = "33")]
        SetModel(super::DesktopSetModel),
        #[prost(message, tag = "34")]
        SetEffort(super::DesktopSetEffort),
        #[prost(message, tag = "40")]
        Worktrees(super::DesktopWorktreeRequest),
        #[prost(message, tag = "41")]
        Projects(super::DesktopProjectRequest),
        #[prost(message, tag = "42")]
        SetLocale(super::DesktopSetLocale),
        #[prost(message, tag = "43")]
        SetPresence(super::DesktopSetPresence),
        #[prost(message, tag = "44")]
        Runtimes(super::DesktopRuntimeRequest),
        #[prost(message, tag = "45")]
        Integrations(super::DesktopIntegrationRequest),
        #[prost(message, tag = "46")]
        Sessions(super::DesktopSessionRequest),
        #[prost(message, tag = "47")]
        ReadFilePreview(super::DesktopReadFilePreview),
        #[prost(message, tag = "48")]
        Observe(super::DesktopObservationRequest),
        #[prost(message, tag = "49")]
        Subscriptions(super::DesktopSubscriptionRequest),
        #[prost(message, tag = "50")]
        Remote(super::DesktopRemoteRequest),
        #[prost(message, tag = "51")]
        Attachments(super::DesktopAttachmentRequest),
        #[prost(message, tag = "52")]
        Maintenance(super::DesktopMaintenanceRequest),
        #[prost(message, tag = "53")]
        ReadFilePreviewImage(super::DesktopReadFilePreviewImage),
        #[prost(message, tag = "54")]
        Service(super::DesktopServiceRequest),
        #[prost(message, tag = "55")]
        ReadAccountUsage(super::DesktopReadAccountUsage),
        #[prost(message, tag = "56")]
        ResourceTransfer(super::DesktopResourceTransfer),
        #[prost(message, tag = "57")]
        ReadHostMetrics(super::DesktopReadHostMetrics),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadSettings {}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopUpdateSettings {
    #[prost(uint64, tag = "1")]
    pub expected_revision: u64,
    #[prost(message, optional, tag = "2")]
    pub patch: ::core::option::Option<HostSettingsPatch>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSelectView {
    /// 不带表示离开会话页面；只改变此连接的查看对象。
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadConversation {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, optional, tag = "2")]
    pub before: ::core::option::Option<u64>,
    /// 1..200；还要受连接的 encoded-byte budget 限制。
    #[prost(uint32, tag = "3")]
    pub limit: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSubmitInput {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub text: ::prost::alloc::string::String,
    /// 已经由本连接主体上传的附件 ID；权限/过期与总量由 Host 裁决。
    #[prost(string, repeated, tag = "3")]
    pub attachments: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(enumeration = "SubmitMode", tag = "4")]
    pub mode: i32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopInterrupt {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
/// 一页会话摘要与 Host 元数据；正文和工具明细单独按需读取。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopReadSnapshot {
    #[prost(string, optional, tag = "1")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
    #[prost(message, optional, tag = "3")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
    /// Absent keeps the unfiltered desktop snapshot contract.
    #[prost(message, optional, tag = "4")]
    pub history: ::core::option::Option<DesktopHistoryQuery>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopHistoryQuery {
    #[prost(enumeration = "DesktopHistorySessionFilter", tag = "3")]
    pub status: i32,
    /// Additional rows for search, focused projects or manually expanded groups.
    #[prost(message, repeated, tag = "4")]
    pub slices: ::prost::alloc::vec::Vec<DesktopHistorySlice>,
    /// Open/persisted tabs can be resolved by service address or native ID.
    #[prost(message, repeated, tag = "5")]
    pub include_sessions: ::prost::alloc::vec::Vec<SessionAddress>,
    #[prost(oneof = "desktop_history_query::Preview", tags = "1, 2")]
    pub preview: ::core::option::Option<desktop_history_query::Preview>,
}
/// Nested message and enum types in `DesktopHistoryQuery`.
pub mod desktop_history_query {
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Preview {
        #[prost(uint32, tag = "1")]
        RecentPerProject(u32),
        #[prost(uint32, tag = "2")]
        ActiveDays(u32),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHistorySlice {
    #[prost(string, tag = "3")]
    pub query: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopHistorySessionFilter", tag = "4")]
    pub status: i32,
    #[prost(uint32, optional, tag = "5")]
    pub max_sessions: ::core::option::Option<u32>,
    #[prost(oneof = "desktop_history_slice::Scope", tags = "1, 2")]
    pub scope: ::core::option::Option<desktop_history_slice::Scope>,
}
/// Nested message and enum types in `DesktopHistorySlice`.
pub mod desktop_history_slice {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Scope {
        #[prost(string, tag = "1")]
        Project(::prost::alloc::string::String),
        #[prost(bool, tag = "2")]
        Unassigned(bool),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHistoryGroup {
    #[prost(string, optional, tag = "1")]
    pub project: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint64, tag = "2")]
    pub total: u64,
    #[prost(uint64, tag = "3")]
    pub preview: u64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopSnapshot {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, repeated, tag = "3")]
    pub projects: ::prost::alloc::vec::Vec<DesktopProject>,
    #[prost(message, repeated, tag = "4")]
    pub sessions: ::prost::alloc::vec::Vec<DesktopSessionSummary>,
    #[prost(message, repeated, tag = "5")]
    pub attention: ::prost::alloc::vec::Vec<DesktopAttention>,
    /// 只有 owner 投影可带此项；DTO 解码不替代服务端授权。
    #[prost(message, optional, tag = "6")]
    pub settings: ::core::option::Option<HostSettingsSnapshot>,
    #[prost(string, optional, tag = "7")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// Group counts for the requested preview, on its first page.
    #[prost(message, repeated, tag = "8")]
    pub history_groups: ::prost::alloc::vec::Vec<DesktopHistoryGroup>,
    #[prost(bool, tag = "9")]
    pub history_has_more: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopProject {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub path: ::prost::alloc::string::String,
    #[prost(bool, tag = "4")]
    pub git: bool,
    #[prost(enumeration = "ProjectAvailability", tag = "5")]
    pub availability: i32,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionSummary {
    #[prost(message, optional, tag = "1")]
    pub address: ::core::option::Option<SessionAddress>,
    #[prost(string, optional, tag = "2")]
    pub native_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, tag = "3")]
    pub title: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub cwd: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "5")]
    pub project_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(int64, tag = "6")]
    pub updated_ms: i64,
    #[prost(message, optional, tag = "7")]
    pub state: ::core::option::Option<DesktopSessionState>,
    #[prost(message, optional, tag = "8")]
    pub capabilities: ::core::option::Option<DesktopSessionCapabilities>,
    #[prost(message, optional, tag = "9")]
    pub error: ::core::option::Option<Failure>,
    #[prost(message, optional, tag = "10")]
    pub presentation: ::core::option::Option<DesktopSessionPresentation>,
    #[prost(message, optional, tag = "11")]
    pub source: ::core::option::Option<SessionSourceInfo>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionState {
    #[prost(bool, tag = "1")]
    pub running: bool,
    #[prost(bool, tag = "2")]
    pub waiting_approval: bool,
    #[prost(bool, tag = "3")]
    pub waiting_input: bool,
    #[prost(bool, tag = "4")]
    pub read_only: bool,
    #[prost(bool, tag = "5")]
    pub closing: bool,
    #[prost(bool, tag = "6")]
    pub archived: bool,
    #[prost(bool, tag = "7")]
    pub unread: bool,
    #[prost(int64, optional, tag = "8")]
    pub running_since_ms: ::core::option::Option<i64>,
    #[prost(int64, optional, tag = "9")]
    pub waiting_since_ms: ::core::option::Option<i64>,
    /// 这一轮已结束，后台命令（后台运行的 Bash、Monitor）仍在运行。不影响 running 的语义。
    #[prost(bool, tag = "10")]
    pub background: bool,
}
/// 显示/交互能力，不是授权。Host 仍根据实际状态和身份校验每次操作。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionCapabilities {
    #[prost(bool, tag = "1")]
    pub send: bool,
    #[prost(bool, tag = "2")]
    pub steer: bool,
    #[prost(bool, tag = "3")]
    pub enqueue: bool,
    #[prost(bool, tag = "4")]
    pub interrupt: bool,
    #[prost(bool, tag = "5")]
    pub approve: bool,
    #[prost(bool, tag = "6")]
    pub answer: bool,
    #[prost(bool, tag = "7")]
    pub fork: bool,
    #[prost(bool, tag = "8")]
    pub join: bool,
    #[prost(bool, tag = "9")]
    pub resume: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAttention {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(enumeration = "DesktopAttentionKind", tag = "3")]
    pub kind: i32,
    #[prost(string, tag = "4")]
    pub message: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadToolOutput {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub tool_id: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "3")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// 1..65536 UTF-8 bytes；cursor 绑定 Host epoch/资源/version/位置。
    #[prost(uint32, tag = "4")]
    pub max_bytes: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadPendingDetail {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "3")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "4")]
    pub max_bytes: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadImage {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub image_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRespondChoice {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub pending_id: ::prost::alloc::string::String,
    /// 必须来自当前 pending 的 choices，并由 Host 再次绑定 attempt/权限检查。
    #[prost(string, tag = "3")]
    pub choice_id: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "4")]
    pub review_token: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "5")]
    pub feedback: ::core::option::Option<::prost::alloc::string::String>,
}
/// 回答问题类 pending：DesktopPending.questions 中每题一条，按 index 对应。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopRespondAnswers {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "3")]
    pub answers: ::prost::alloc::vec::Vec<QuestionAnswer>,
}
/// Cursor 绑定 identity/session/queue revision；变化后旧 cursor 必须拒绝并重读。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadQueue {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, optional, tag = "2")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "3")]
    pub limit: u32,
}
/// 只包含仍待发送的输入，不把缺席或读取结束当作执行完成。
/// 文本完整且不裁剪；Host 必须同时遵守 encoded-byte budget。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopQueuePage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(bool, tag = "4")]
    pub paused: bool,
    #[prost(message, optional, tag = "5")]
    pub pause_error: ::core::option::Option<Failure>,
    #[prost(message, repeated, tag = "6")]
    pub items: ::prost::alloc::vec::Vec<DesktopQueuedInput>,
    #[prost(string, optional, tag = "7")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// 队列最多容纳的输入数（Host 的上限）；满时 Enqueue 与 Send 排队被拒绝。
    #[prost(uint32, tag = "8")]
    pub limit: u32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopQueuedInput {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub text: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "3")]
    pub attachments: ::prost::alloc::vec::Vec<ImageRef>,
    /// 普通 Send 在当前 turn 结束后发送；不是显式 Enqueue。
    #[prost(bool, tag = "4")]
    pub held_send: bool,
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
/// 原地编辑文字；附件/ID/顺序不变。空文字是否仍有附件由 Host 裁决。
/// 不先从队列移入 client 草稿，不创建需要断连释放的编辑占位。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopEditQueued {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub queue_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub expected_revision: u64,
    #[prost(string, tag = "4")]
    pub text: ::prost::alloc::string::String,
}
/// 修改按完整队列 revision 乐观并发校验；不是条目下标。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCancelQueued {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub queue_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSteerQueued {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub queue_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResumeQueue {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SlashCommandOption {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub description: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub argument_hint: ::prost::alloc::string::String,
    #[prost(bool, tag = "4")]
    pub builtin: bool,
}
/// 当前配置与待生效配置分开；请求 accepted 不等于已生效。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopSessionConfiguration {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(message, optional, tag = "4")]
    pub permission: ::core::option::Option<Permission>,
    #[prost(message, optional, tag = "5")]
    pub model: ::core::option::Option<Model>,
    #[prost(message, optional, tag = "6")]
    pub effort: ::core::option::Option<Effort>,
    #[prost(message, repeated, tag = "7")]
    pub slash_commands: ::prost::alloc::vec::Vec<SlashCommandOption>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadSessionConfiguration {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadModelOptions {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
}
/// Host 共享探测缓存；client 读取不重复启动同一探测任务。
/// READY + 空 items 是成功的空列表，不能当作未知/正在读取。
/// 最多 200 个模型；同时受 encoded-byte budget 限制，超出须显式失败而非静默裁剪。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopModelOptions {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(enumeration = "Provider", tag = "2")]
    pub provider: i32,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "ModelDiscoveryState", tag = "4")]
    pub state: i32,
    #[prost(message, repeated, tag = "5")]
    pub items: ::prost::alloc::vec::Vec<ModelOption>,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
/// 读取 Host 上该 Agent 当前登录账号的套餐用量。由 Agent 自己用它的登录去取（Claude Code
/// 的 get_usage 控制请求，Codex app-server 的 account/rateLimits/read），Host 与 client
/// 都不接触凭据。Host 每个 Agent 共享一份结果：没读过、上次读取已超过 5 分钟，或 refresh
/// 为真且没有读取在进行时，才启动一次读取；不轮询。不要求 epoch。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadAccountUsage {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(bool, tag = "2")]
    pub refresh: bool,
    /// A visible quota page asks the Host to apply its shorter freshness window.
    #[prost(bool, tag = "3")]
    pub visible: bool,
}
/// READY 带 usage；FAILED 带 error，并保留上次读到的 usage（若有）；LOADING 读取期间也保留
/// 上次的 usage。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopAccountUsage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(enumeration = "Provider", tag = "2")]
    pub provider: i32,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "AccountUsageState", tag = "4")]
    pub state: i32,
    #[prost(message, optional, tag = "5")]
    pub usage: ::core::option::Option<AccountUsage>,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
/// expected_revision 对应 session configuration revision。
/// client 根据 permission.options.risk 做用户确认；Host 校验 provider、可选项、policy 与 Harness 结果。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetPermission {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(enumeration = "PermissionId", tag = "3")]
    pub option: i32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetModel {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(string, tag = "3")]
    pub option: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetEffort {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(string, tag = "3")]
    pub option: ::prost::alloc::string::String,
}
/// 业务 worktree 管理；不包含客户端草稿开关。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorktreeRequest {
    #[prost(oneof = "desktop_worktree_request::Operation", tags = "1, 2, 3, 4, 5")]
    pub operation: ::core::option::Option<desktop_worktree_request::Operation>,
}
/// Nested message and enum types in `DesktopWorktreeRequest`.
pub mod desktop_worktree_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Read(super::DesktopReadWorktrees),
        #[prost(message, tag = "2")]
        ReadSession(super::DesktopReadSessionWorktree),
        #[prost(message, tag = "3")]
        Check(super::DesktopCheckWorktrees),
        #[prost(message, tag = "4")]
        Remove(super::DesktopRemoveWorktree),
        #[prost(message, tag = "5")]
        ReadJob(super::DesktopReadWorktreeJob),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadWorktrees {
    #[prost(string, optional, tag = "1")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadSessionWorktree {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
/// owner 操作，启动检查 job；不清除其他 client 的读取/删除结果。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCheckWorktrees {}
/// owner 操作；expected_revision 是 worktree catalog revision。
/// 即使 force=true 也必须由 Host 拒绝 busy/creating，不能强杀执行。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRemoveWorktree {
    #[prost(string, tag = "1")]
    pub worktree_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(bool, tag = "3")]
    pub force: bool,
}
/// owner 读取；Host 校验 job 所属实例与权限，不按“最近一次删除”返回。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadWorktreeJob {
    #[prost(string, tag = "1")]
    pub job_id: ::prost::alloc::string::String,
}
/// 持久记录里的原生 owner，不冒充服务分配的 SessionAddress。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorktreeOwner {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(string, tag = "2")]
    pub native_session_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorktreeRecord {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub path: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub main: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub sub: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub branch: ::prost::alloc::string::String,
    #[prost(uint64, tag = "6")]
    pub created_ms: u64,
    #[prost(enumeration = "DesktopWorktreeRecordState", tag = "7")]
    pub state: i32,
    #[prost(enumeration = "ProjectAvailability", tag = "8")]
    pub availability: i32,
    #[prost(bool, tag = "9")]
    pub busy: bool,
    #[prost(message, optional, tag = "10")]
    pub owner: ::core::option::Option<DesktopWorktreeOwner>,
    #[prost(message, optional, tag = "11")]
    pub error: ::core::option::Option<Failure>,
}
/// 最多 200 项，并受字节预算约束；cursor 绑定 identity/catalog revision。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopWorktreePage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, repeated, tag = "3")]
    pub records: ::prost::alloc::vec::Vec<DesktopWorktreeRecord>,
    #[prost(string, optional, tag = "4")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// catalog 读取/保存错误，不覆盖 Git 操作的独立结果。
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionWorktree {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopSessionWorktreeState", tag = "4")]
    pub state: i32,
    #[prost(string, optional, tag = "5")]
    pub record_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "6")]
    pub path: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "7")]
    pub branch: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "8")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorktreeJob {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopWorktreeJobKind", tag = "4")]
    pub kind: i32,
    #[prost(enumeration = "DesktopManagementJobState", tag = "5")]
    pub state: i32,
    #[prost(string, optional, tag = "6")]
    pub worktree_id: ::core::option::Option<::prost::alloc::string::String>,
    /// 仅 Remove + Succeeded 有值，false 也必须显式保留。
    #[prost(bool, optional, tag = "7")]
    pub branch_kept: ::core::option::Option<bool>,
    /// Failed/Rejected 必须给稳定 code，例如 worktree_dirty/worktree_busy/git_failed。
    #[prost(message, optional, tag = "8")]
    pub error: ::core::option::Option<Failure>,
    /// 物理删除与记录落盘是两个事实；删除成功后保存失败也必须显式报告。
    #[prost(message, optional, tag = "9")]
    pub persistence_error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopProjectRequest {
    #[prost(oneof = "desktop_project_request::Operation", tags = "1, 2, 3, 4, 5, 6")]
    pub operation: ::core::option::Option<desktop_project_request::Operation>,
}
/// Nested message and enum types in `DesktopProjectRequest`.
pub mod desktop_project_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Read(super::DesktopReadProjects),
        #[prost(message, tag = "2")]
        Add(super::DesktopAddProject),
        #[prost(message, tag = "3")]
        Remove(super::DesktopRemoveProject),
        #[prost(message, tag = "4")]
        Import(super::DesktopImportProjects),
        #[prost(message, tag = "5")]
        ReadImport(super::DesktopReadProjectImport),
        #[prost(message, tag = "6")]
        Workspace(super::DesktopWorkspaceOperation),
    }
}
/// Workspace Git commands refer to registered projects on this Host. Trusted directories
/// are granted by the local Host administrator and can only be listed over the wire.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceOperation {
    /// With github_repo, omit icon resolution and transfer. Legacy Hosts ignore
    /// this hint and still return usable repository metadata.
    #[prost(bool, tag = "16")]
    pub github_repo_omit_icon: bool,
    #[prost(
        oneof = "desktop_workspace_operation::Operation",
        tags = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 17, 18, 19"
    )]
    pub operation: ::core::option::Option<desktop_workspace_operation::Operation>,
}
/// Nested message and enum types in `DesktopWorkspaceOperation`.
pub mod desktop_workspace_operation {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(bool, tag = "1")]
        Roots(bool),
        #[prost(string, tag = "2")]
        Status(::prost::alloc::string::String),
        #[prost(string, tag = "3")]
        Fetch(::prost::alloc::string::String),
        #[prost(string, tag = "4")]
        Pull(::prost::alloc::string::String),
        #[prost(string, tag = "5")]
        Push(::prost::alloc::string::String),
        #[prost(string, tag = "6")]
        Verify(::prost::alloc::string::String),
        #[prost(message, tag = "7")]
        Clone(super::DesktopWorkspaceClone),
        #[prost(message, tag = "8")]
        Diff(super::DesktopWorkspaceDiff),
        #[prost(message, tag = "9")]
        Apply(super::DesktopWorkspaceApply),
        #[prost(bool, tag = "10")]
        GithubStatus(bool),
        #[prost(string, tag = "11")]
        GithubRepo(::prost::alloc::string::String),
        #[prost(message, tag = "12")]
        GithubIssues(super::GithubIssueSearch),
        #[prost(message, tag = "13")]
        GithubIssue(super::GithubIssueLookup),
        #[prost(message, tag = "14")]
        GithubPull(super::GithubPullLookup),
        /// Bypass the Host cache for this registered project ID.
        #[prost(string, tag = "15")]
        GithubRepoRefresh(::prost::alloc::string::String),
        #[prost(message, tag = "17")]
        ListDirectory(super::DesktopWorkspacePath),
        #[prost(message, tag = "18")]
        PreviewFile(super::DesktopWorkspacePath),
        #[prost(message, tag = "19")]
        FileDiff(super::DesktopWorkspacePath),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspacePath {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub path: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceEntry {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(bool, tag = "2")]
    pub directory: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopWorkspaceDirectory {
    #[prost(message, repeated, tag = "1")]
    pub entries: ::prost::alloc::vec::Vec<DesktopWorkspaceEntry>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceClone {
    #[prost(string, tag = "1")]
    pub root: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub url: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub branch: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceDiff {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(string, repeated, tag = "2")]
    pub paths: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceApply {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub patch: ::core::option::Option<DesktopWorkspacePatch>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspacePatch {
    #[prost(string, tag = "1")]
    pub base: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "2")]
    pub patch: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopWorkspaceReply {
    #[prost(
        oneof = "desktop_workspace_reply::Result",
        tags = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12"
    )]
    pub result: ::core::option::Option<desktop_workspace_reply::Result>,
}
/// Nested message and enum types in `DesktopWorkspaceReply`.
pub mod desktop_workspace_reply {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "1")]
        Roots(super::DesktopWorkspaceRoots),
        #[prost(message, tag = "2")]
        Status(super::DesktopWorkspaceStatus),
        #[prost(string, tag = "3")]
        Message(::prost::alloc::string::String),
        #[prost(message, tag = "4")]
        Patch(super::DesktopWorkspacePatch),
        #[prost(message, tag = "5")]
        Cloned(super::DesktopWorkspaceCloned),
        #[prost(message, tag = "6")]
        GithubStatus(super::GithubStatus),
        #[prost(message, tag = "7")]
        GithubRepo(super::GithubRepo),
        #[prost(message, tag = "8")]
        GithubIssues(super::GithubIssues),
        #[prost(message, tag = "9")]
        GithubIssue(super::GithubIssue),
        #[prost(message, tag = "10")]
        GithubPull(super::GithubPull),
        #[prost(message, tag = "11")]
        Directory(super::DesktopWorkspaceDirectory),
        #[prost(string, tag = "12")]
        Text(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubIssueSearch {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub query: ::prost::alloc::string::String,
    #[prost(bool, tag = "3")]
    pub upstream: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubIssueLookup {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub number: u32,
    #[prost(bool, tag = "3")]
    pub upstream: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubPullLookup {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    /// Empty for the registered project, otherwise a linked worktree on this Host.
    #[prost(string, tag = "2")]
    pub checkout: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubQuota {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub remaining: u32,
    #[prost(uint32, tag = "3")]
    pub limit: u32,
    #[prost(int64, tag = "4")]
    pub reset_unix_seconds: i64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GithubStatus {
    #[prost(bool, tag = "1")]
    pub available: bool,
    #[prost(bool, tag = "2")]
    pub authenticated: bool,
    #[prost(string, tag = "3")]
    pub account: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub message: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "5")]
    pub buckets: ::prost::alloc::vec::Vec<GithubQuota>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubRepo {
    #[prost(string, tag = "1")]
    pub slug: ::prost::alloc::string::String,
    #[prost(bool, tag = "2")]
    pub is_fork: bool,
    #[prost(string, tag = "3")]
    pub parent_slug: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "4")]
    pub icon_png: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GithubIssues {
    #[prost(message, repeated, tag = "1")]
    pub issues: ::prost::alloc::vec::Vec<GithubIssue>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GithubIssue {
    #[prost(uint32, tag = "1")]
    pub number: u32,
    #[prost(string, tag = "2")]
    pub title: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub state: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub url: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub author: ::prost::alloc::string::String,
    #[prost(string, tag = "6")]
    pub body: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "7")]
    pub comments: ::prost::alloc::vec::Vec<GithubComment>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubComment {
    #[prost(string, tag = "1")]
    pub author: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub body: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct GithubPull {
    #[prost(uint32, tag = "1")]
    pub number: u32,
    #[prost(string, tag = "2")]
    pub title: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub state: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub url: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub head: ::prost::alloc::string::String,
    #[prost(string, tag = "6")]
    pub base: ::prost::alloc::string::String,
    #[prost(string, tag = "7")]
    pub checks_state: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "8")]
    pub failed_checks: ::prost::alloc::vec::Vec<GithubCheck>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct GithubCheck {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub url: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceRoots {
    #[prost(string, repeated, tag = "1")]
    pub roots: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopWorkspaceStatus {
    #[prost(string, tag = "1")]
    pub branch: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub head: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub upstream: ::prost::alloc::string::String,
    #[prost(uint32, tag = "4")]
    pub ahead: u32,
    #[prost(uint32, tag = "5")]
    pub behind: u32,
    #[prost(string, tag = "6")]
    pub remote_url: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "7")]
    pub files: ::prost::alloc::vec::Vec<DesktopWorkspaceFile>,
    #[prost(string, repeated, tag = "8")]
    pub worktrees: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceFile {
    #[prost(string, tag = "1")]
    pub path: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub status: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWorkspaceCloned {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub path: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadProjects {
    #[prost(string, optional, tag = "1")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
}
/// Host 所在机器的路径，client 不用本机 filesystem 解释它。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAddProject {
    #[prost(string, tag = "1")]
    pub path: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(string, optional, tag = "3")]
    pub name: ::core::option::Option<::prost::alloc::string::String>,
}
/// 只从项目列表移除，不删除文件夹。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRemoveProject {
    #[prost(string, tag = "1")]
    pub project_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
/// sources 必须明确、非空且不重复；不默认导入所有来源。
/// expected_revision 属于 project catalog；接受后启动异步 job，完成时不能覆盖其他修改。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopImportProjects {
    #[prost(enumeration = "Provider", repeated, tag = "1")]
    pub sources: ::prost::alloc::vec::Vec<i32>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadProjectImport {
    #[prost(string, tag = "1")]
    pub job_id: ::prost::alloc::string::String,
}
/// 有独立 project catalog revision，供项目修改做并发校验。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopProjectPage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, repeated, tag = "3")]
    pub projects: ::prost::alloc::vec::Vec<DesktopProject>,
    #[prost(string, optional, tag = "4")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
/// 来源的每个候选目录恰好计入一项。
/// already_listed：已在项目列表中，或本次导入中已由同一来源 / 更早来源加入。
/// unavailable：目录不存在，或不能作为项目（主目录、根目录、临时目录、worktree）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopProjectImportCounts {
    #[prost(uint64, tag = "1")]
    pub added: u64,
    #[prost(uint64, tag = "2")]
    pub already_listed: u64,
    #[prost(uint64, tag = "3")]
    pub unavailable: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopProjectImportOutcome {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(oneof = "desktop_project_import_outcome::Result", tags = "2, 3")]
    pub result: ::core::option::Option<desktop_project_import_outcome::Result>,
}
/// Nested message and enum types in `DesktopProjectImportOutcome`.
pub mod desktop_project_import_outcome {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "2")]
        Counts(super::DesktopProjectImportCounts),
        #[prost(message, tag = "3")]
        Error(super::Failure),
    }
}
/// 成功必须覆盖全部 sources，且每个来源成功；部分失败用 Failed + 逐来源结果。
/// Running 可带已完成来源，Succeeded 仍需检查 persistence_error，不能假称落盘成功。
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopProjectImportJob {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopManagementJobState", tag = "4")]
    pub state: i32,
    #[prost(enumeration = "Provider", repeated, tag = "5")]
    pub sources: ::prost::alloc::vec::Vec<i32>,
    #[prost(message, repeated, tag = "6")]
    pub outcomes: ::prost::alloc::vec::Vec<DesktopProjectImportOutcome>,
    #[prost(message, optional, tag = "7")]
    pub error: ::core::option::Option<Failure>,
    #[prost(message, optional, tag = "8")]
    pub persistence_error: ::core::option::Option<Failure>,
}
/// Connection-local; must not change another client's projection or global settings.
/// Auto is resolved by the client before sending. Unknown values are rejected.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetLocale {
    #[prost(enumeration = "DesktopClientLocale", tag = "1")]
    pub locale: i32,
}
/// Connection-local visibility, independent of selected view (DesktopSelectView).
/// Closing the list retains selection; disconnect releases this presence only.
/// It never cancels execution, consumes approval or marks another client's view read.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetPresence {
    #[prost(bool, tag = "1")]
    pub list_open: bool,
    #[prost(bool, tag = "2")]
    pub notifications_open: bool,
}
/// Owner-only; detection uses the Host account environment, not the client's PATH.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRuntimeRequest {
    #[prost(oneof = "desktop_runtime_request::Operation", tags = "1, 2, 3")]
    pub operation: ::core::option::Option<desktop_runtime_request::Operation>,
}
/// Nested message and enum types in `DesktopRuntimeRequest`.
pub mod desktop_runtime_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Read(super::DesktopReadRuntimes),
        #[prost(message, tag = "2")]
        Detect(super::DesktopDetectRuntimes),
        #[prost(message, tag = "3")]
        ReadJob(super::DesktopReadRuntimeJob),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadRuntimes {}
/// Requires epoch. Starts a job covering both providers; reply carries that job ID.
/// Concurrent detection is coalesced by Host, never run from the UI event loop.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopDetectRuntimes {}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadRuntimeJob {
    #[prost(string, tag = "1")]
    pub job_id: ::prost::alloc::string::String,
}
/// A version probe is not an authenticated Harness handshake or login check.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResolvedRuntime {
    /// Host path, at most 32768 UTF-8 bytes; never resolved on the client.
    #[prost(string, tag = "1")]
    pub executable: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopRuntimeSource", tag = "2")]
    pub source: i32,
    /// At most 16384 UTF-8 bytes. Empty output is preserved, not fabricated.
    #[prost(string, tag = "3")]
    pub version: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRuntimeProbe {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    /// May retain the previous outcome while a new probe is running.
    #[prost(bool, tag = "2")]
    pub busy: bool,
    /// Absent means no probe result yet, not success or an empty executable.
    #[prost(oneof = "desktop_runtime_probe::Result", tags = "3, 4")]
    pub result: ::core::option::Option<desktop_runtime_probe::Result>,
}
/// Nested message and enum types in `DesktopRuntimeProbe`.
pub mod desktop_runtime_probe {
    /// Absent means no probe result yet, not success or an empty executable.
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "3")]
        Runtime(super::DesktopResolvedRuntime),
        #[prost(message, tag = "4")]
        Error(super::Failure),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResolvedHostTool {
    /// Host path, at most 32768 UTF-8 bytes; never resolved on the client.
    #[prost(string, tag = "1")]
    pub executable: ::prost::alloc::string::String,
    /// At most 16384 UTF-8 bytes. Empty output is preserved, not fabricated.
    #[prost(string, tag = "2")]
    pub version: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopHostToolAuthState", tag = "3")]
    pub auth: i32,
    /// Account login name when authenticated (e.g. GitHub handle), at most 256 UTF-8 bytes.
    #[prost(string, tag = "4")]
    pub account: ::prost::alloc::string::String,
    /// Optional diagnostic note (e.g. why authentication is missing or failed), at most 1024 UTF-8 bytes.
    #[prost(string, tag = "5")]
    pub note: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHostToolProbe {
    #[prost(enumeration = "DesktopHostTool", tag = "1")]
    pub tool: i32,
    /// May retain the previous outcome while a new probe is running.
    #[prost(bool, tag = "2")]
    pub busy: bool,
    /// Absent means no probe result yet, not success or missing.
    #[prost(oneof = "desktop_host_tool_probe::Result", tags = "3, 4")]
    pub result: ::core::option::Option<desktop_host_tool_probe::Result>,
}
/// Nested message and enum types in `DesktopHostToolProbe`.
pub mod desktop_host_tool_probe {
    /// Absent means no probe result yet, not success or missing.
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "3")]
        Resolved(super::DesktopResolvedHostTool),
        #[prost(message, tag = "4")]
        Error(super::Failure),
    }
}
/// No environment variables or credentials are exposed through this projection.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopRuntimeSnapshot {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(enumeration = "DesktopLoginEnvironmentState", tag = "3")]
    pub login_env: i32,
    /// Required for FALLBACK; process environment remains usable, capture did not succeed.
    #[prost(message, optional, tag = "4")]
    pub login_env_error: ::core::option::Option<Failure>,
    /// At most one entry per provider; missing entry means not known yet.
    #[prost(message, repeated, tag = "5")]
    pub probes: ::prost::alloc::vec::Vec<DesktopRuntimeProbe>,
    /// Host basic CLI dependencies (git, gh, ssh); empty on older Hosts.
    #[prost(message, repeated, tag = "6")]
    pub host_tools: ::prost::alloc::vec::Vec<DesktopHostToolProbe>,
}
/// Succeeded means both providers resolved, not merely that the worker returned.
/// Failed preserves all completed outcomes, including partial success.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopRuntimeDetectionJob {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopManagementJobState", tag = "4")]
    pub state: i32,
    #[prost(message, repeated, tag = "5")]
    pub outcomes: ::prost::alloc::vec::Vec<DesktopRuntimeProbe>,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopIntegrationRequest {
    #[prost(oneof = "desktop_integration_request::Operation", tags = "1, 2, 3")]
    pub operation: ::core::option::Option<desktop_integration_request::Operation>,
}
/// Nested message and enum types in `DesktopIntegrationRequest`.
pub mod desktop_integration_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Read(super::DesktopReadIntegrations),
        #[prost(message, tag = "2")]
        Change(super::DesktopChangeIntegration),
        #[prost(message, tag = "3")]
        ReadJob(super::DesktopReadIntegrationJob),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadIntegrations {}
/// Owner + epoch; expected_revision is the provider's IntegrationStatus revision.
/// Host checks platform/provider support and serializes changes for that provider.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopChangeIntegration {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(enumeration = "DesktopIntegrationAction", tag = "3")]
    pub action: i32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadIntegrationJob {
    #[prost(string, tag = "1")]
    pub job_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopIntegrationStatus {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(bool, tag = "2")]
    pub supported: bool,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopIntegrationState", tag = "4")]
    pub state: i32,
    /// INSTALLED only: absent means no trust step or unknown hashes, distinct from false.
    #[prost(bool, optional, tag = "5")]
    pub trusted: ::core::option::Option<bool>,
    #[prost(bool, tag = "6")]
    pub busy: bool,
    /// Required for UNAVAILABLE; an operation failure is instead reported by its job.
    #[prost(message, optional, tag = "7")]
    pub error: ::core::option::Option<Failure>,
    /// What the Host's own last change of this plugin came to: the update a check queues for
    /// an outdated plugin, or the hook forwarder a check refreshes. No client job reports it.
    /// Absent when none happened since a change of this plugin was last asked or ended.
    #[prost(message, optional, tag = "8")]
    pub auto_update: ::core::option::Option<DesktopIntegrationAutoUpdate>,
    /// Last valid report received by this Host (Unix seconds). Absent if unseen.
    #[prost(uint64, optional, tag = "9")]
    pub last_hook_unix: ::core::option::Option<u64>,
    /// direct, current, outdated, missing, unreadable or source unavailable.
    /// Empty for older Hosts or before the check completes.
    #[prost(string, tag = "10")]
    pub hook_forwarder: ::prost::alloc::string::String,
    /// Distinguishes disabled plugins from missing ones.
    #[prost(bool, tag = "11")]
    pub disabled: bool,
    /// Newest first, up to five reports since the Host started. No payloads.
    #[prost(message, repeated, tag = "12")]
    pub recent_hooks: ::prost::alloc::vec::Vec<DesktopHookReceipt>,
    #[prost(bool, tag = "13")]
    pub can_test_forwarder: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHookReceipt {
    #[prost(uint64, tag = "1")]
    pub received_unix: u64,
    #[prost(string, tag = "2")]
    pub event: ::prost::alloc::string::String,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopIntegrationStillOutdated {}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopIntegrationAutoUpdate {
    #[prost(oneof = "desktop_integration_auto_update::Outcome", tags = "1, 2, 3")]
    pub outcome: ::core::option::Option<desktop_integration_auto_update::Outcome>,
}
/// Nested message and enum types in `DesktopIntegrationAutoUpdate`.
pub mod desktop_integration_auto_update {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Outcome {
        /// The plugin version now installed.
        #[prost(string, tag = "1")]
        UpdatedTo(::prost::alloc::string::String),
        /// The update ran, but the Agent still lists the older plugin.
        #[prost(message, tag = "2")]
        StillOutdated(super::DesktopIntegrationStillOutdated),
        /// Codes integration_update_failed or forwarder_update_failed; message is English.
        #[prost(message, tag = "3")]
        Failed(super::Failure),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopIntegrationSnapshot {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    /// At most one entry per provider; empty means no status read yet.
    #[prost(message, repeated, tag = "3")]
    pub statuses: ::prost::alloc::vec::Vec<DesktopIntegrationStatus>,
}
/// Closing a client notice does not erase a job or its failure for other clients.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopIntegrationJob {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "Provider", tag = "4")]
    pub provider: i32,
    #[prost(enumeration = "DesktopIntegrationAction", tag = "5")]
    pub action: i32,
    #[prost(enumeration = "DesktopManagementJobState", tag = "6")]
    pub state: i32,
    /// Optional rechecked status; must match provider. Succeeded requires a non-busy result.
    #[prost(message, optional, tag = "7")]
    pub result: ::core::option::Option<DesktopIntegrationStatus>,
    #[prost(message, optional, tag = "8")]
    pub error: ::core::option::Option<Failure>,
}
/// Mutations require epoch. For operations carrying input, Request.id is its idempotency
/// key. Host validates content conflicts, native execution ownership and path authorization.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionRequest {
    #[prost(oneof = "desktop_session_request::Operation", tags = "1, 2, 3, 4, 5, 6, 7")]
    pub operation: ::core::option::Option<desktop_session_request::Operation>,
}
/// Nested message and enum types in `DesktopSessionRequest`.
pub mod desktop_session_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Create(super::DesktopCreateSession),
        #[prost(message, tag = "2")]
        Resume(super::DesktopResumeSession),
        #[prost(message, tag = "3")]
        Join(super::DesktopJoinSession),
        #[prost(message, tag = "4")]
        Fork(super::DesktopForkSession),
        #[prost(message, tag = "5")]
        SetMarks(super::DesktopSetSessionMarks),
        #[prost(message, tag = "6")]
        ReadMarks(super::DesktopReadSessionMarks),
        #[prost(message, tag = "7")]
        ReadInput(super::DesktopReadInput),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSubmittedPrompt {
    #[prost(string, tag = "1")]
    pub text: ::prost::alloc::string::String,
    /// Already uploaded by this authenticated principal; Host verifies ownership/expiry.
    #[prost(string, repeated, tag = "2")]
    pub attachments: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
/// Only sent on first submission. Unsent drafts/provider/location choices stay in client.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCreateSession {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    #[prost(message, optional, tag = "4")]
    pub input: ::core::option::Option<DesktopSubmittedPrompt>,
    #[prost(enumeration = "PermissionId", optional, tag = "5")]
    pub permission: ::core::option::Option<i32>,
    #[prost(string, optional, tag = "6")]
    pub model: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "7")]
    pub effort: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bool, tag = "8")]
    pub worktree: bool,
    /// The session this draft was started from; only with `directory`, which it then lets
    /// be that session's folder although no project lists it.
    #[prost(message, optional, tag = "10")]
    pub source: ::core::option::Option<SessionAddress>,
    #[prost(oneof = "desktop_create_session::Location", tags = "2, 3, 9")]
    pub location: ::core::option::Option<desktop_create_session::Location>,
}
/// Nested message and enum types in `DesktopCreateSession`.
pub mod desktop_create_session {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Location {
        #[prost(string, tag = "2")]
        ProjectId(::prost::alloc::string::String),
        /// Host path, never interpreted against the client filesystem. A listed project's
        /// folder, or, with `source`, that session's own folder (its main checkout when it
        /// runs in a Meerkat worktree). Desktop profile only for the latter.
        #[prost(string, tag = "3")]
        Directory(::prost::alloc::string::String),
        /// The Host's folder for sessions without a project: one of its own is made for the
        /// session, named after its first message. Desktop profile only.
        #[prost(message, tag = "9")]
        DefaultLocation(super::DesktopDefaultLocation),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopDefaultLocation {}
/// No input: adopt historical session without running a turn. With input: atomically
/// resume/adopt and submit (Wake). Same native session cannot acquire two execution owners.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResumeSession {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(message, optional, tag = "2")]
    pub input: ::core::option::Option<DesktopSubmittedPrompt>,
}
/// Adopt a live native session only when its Harness supports Join; no input is sent.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopJoinSession {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
/// A submitted fork creates a distinct execution identity. The client retains its draft
/// until the request succeeds; request/receipt uncertainty never permits automatic resend.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopForkSession {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    /// Native reply anchor; absent means entire source, empty is invalid.
    #[prost(string, optional, tag = "2")]
    pub through: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "3")]
    pub input: ::core::option::Option<DesktopSubmittedPrompt>,
}
/// Host-level shared marks. At least one field; false is a change, not absence.
/// expected_revision belongs to this session's marks, not configuration or catalog.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetSessionMarks {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(bool, optional, tag = "3")]
    pub archived: ::core::option::Option<bool>,
    #[prost(bool, optional, tag = "4")]
    pub unread: ::core::option::Option<bool>,
}
/// Accepted/Queued is not native execution completion. Input ID remains queryable.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSubmissionReceipt {
    #[prost(string, tag = "1")]
    pub input_id: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopSubmissionDisposition", tag = "2")]
    pub disposition: i32,
    /// Required for Queued; optional for Accepted (input may already have left its queue).
    #[prost(string, optional, tag = "3")]
    pub queue_id: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionOpened {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    /// Stable service address; never derived from a native ID that may not exist yet.
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    /// Absent for Resume/Join without submitted input; no fabricated input record.
    #[prost(message, optional, tag = "4")]
    pub input: ::core::option::Option<DesktopSubmissionReceipt>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadFilePreview {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    /// Link as written in the transcript. Relative paths use Host session cwd/home.
    /// Host validates read authorization and non-regular files before reading.
    #[prost(string, tag = "2")]
    pub target: ::prost::alloc::string::String,
}
/// The bytes of the image file a preview link points to, resolved as DesktopReadFilePreview
/// resolves `target`. Answered with DesktopImageData: PNG or JPEG of at most 1 MiB (the
/// preview's read limit); image_too_large, image_unavailable (other formats), not_an_image.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadFilePreviewImage {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub target: ::prost::alloc::string::String,
}
/// One-based inclusive line range, as Host resolved it; end >= start.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPreviewLines {
    #[prost(uint64, tag = "1")]
    pub start: u64,
    #[prost(uint64, tag = "2")]
    pub end: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPreviewText {
    /// Host reads at most 1 MiB source bytes, cut at a line end if truncated.
    /// Lossy UTF-8 decoding can expand to 3 MiB; no silent wire truncation.
    #[prost(string, tag = "1")]
    pub text: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub language: ::prost::alloc::string::String,
    /// MARKDOWN is limited to 128 KiB and cannot have truncated/large_markdown set.
    #[prost(enumeration = "DesktopPreviewTextFormat", tag = "3")]
    pub format: i32,
    #[prost(bool, tag = "4")]
    pub truncated: bool,
    /// Markdown too large for rendered view is shown as source.
    #[prost(bool, tag = "5")]
    pub large_markdown: bool,
}
/// Text rendering/highlighting is client-local, based on returned source/language.
/// A remote path must never trigger local filesystem reads or default-app launches.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopFilePreview {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "3")]
    pub path: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "4")]
    pub lines: ::core::option::Option<DesktopPreviewLines>,
    #[prost(oneof = "desktop_file_preview::Content", tags = "5, 6, 7, 8")]
    pub content: ::core::option::Option<desktop_file_preview::Content>,
}
/// Nested message and enum types in `DesktopFilePreview`.
pub mod desktop_file_preview {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Content {
        #[prost(message, tag = "5")]
        Text(super::DesktopPreviewText),
        /// An image file: id `file`, no metadata; its bytes come from
        /// DesktopReadFilePreviewImage with the same target.
        #[prost(message, tag = "6")]
        Image(super::ImageRef),
        #[prost(enumeration = "super::DesktopPreviewUnavailable", tag = "7")]
        Unavailable(i32),
        #[prost(message, tag = "8")]
        Error(super::Failure),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadSessionMarks {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionMarks {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(bool, tag = "4")]
    pub archived: bool,
    #[prost(bool, tag = "5")]
    pub unread: bool,
    /// Persistence failures are explicit; do not dismiss them as a successful save.
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
/// Host checks authenticated principal ownership of input_id across the whole instance.
/// Missing after restart/expiry means outcome unknown, never proof of NotSent.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadInput {
    /// Optional filter. Omit to resolve a Create/Fork whose assigned session reply was lost.
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "2")]
    pub input_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopInputRecord {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "3")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "4")]
    pub revision: u64,
    #[prost(enumeration = "InputStatus", tag = "5")]
    pub status: i32,
    #[prost(string, optional, tag = "6")]
    pub queue_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "7")]
    pub native_turn_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "8")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopObservationRequest {
    #[prost(
        oneof = "desktop_observation_request::Operation",
        tags = "1, 2, 3, 4, 5, 6, 7, 8, 9"
    )]
    pub operation: ::core::option::Option<desktop_observation_request::Operation>,
}
/// Nested message and enum types in `DesktopObservationRequest`.
pub mod desktop_observation_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        DeferFork(super::DesktopDeferFork),
        #[prost(message, tag = "2")]
        ReadDeferredFork(super::DesktopReadDeferredFork),
        #[prost(message, tag = "3")]
        CancelDeferredFork(super::DesktopCancelDeferredFork),
        #[prost(message, tag = "4")]
        CommitDeferredFork(super::DesktopCommitDeferredFork),
        #[prost(message, tag = "5")]
        ReadHistoryStatus(super::DesktopReadHistoryStatus),
        #[prost(message, tag = "6")]
        RefreshHistory(super::DesktopRefreshHistory),
        #[prost(message, tag = "7")]
        ReadHistoryJob(super::DesktopReadHistoryJob),
        #[prost(message, tag = "8")]
        ReadAttention(super::DesktopReadAttention),
        #[prost(message, tag = "9")]
        AcknowledgeAttention(super::DesktopAcknowledgeAttention),
    }
}
/// Epoch required. Request.id identifies the intent, scoped to authenticated principal.
/// Draft text/attachments stay in the initiating client. Disconnect does not cancel it.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopDeferFork {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, optional, tag = "2")]
    pub through: ::core::option::Option<::prost::alloc::string::String>,
}
/// Explicit ID only; not another client's current editing state or a global selection.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadDeferredFork {
    #[prost(string, tag = "1")]
    pub intent_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCancelDeferredFork {
    #[prost(string, tag = "1")]
    pub intent_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
/// Epoch + principal + Ready revision required. Atomically consumes the intent and
/// submits a distinct fork, using request.id as input ID; reply is DesktopSessionOpened.
/// The Host never auto-submits when the source becomes ready.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCommitDeferredFork {
    #[prost(string, tag = "1")]
    pub intent_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(message, optional, tag = "3")]
    pub input: ::core::option::Option<DesktopSubmittedPrompt>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopDeferredForkIntent {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "3")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "4")]
    pub revision: u64,
    #[prost(string, optional, tag = "5")]
    pub through: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "DesktopDeferredForkState", tag = "6")]
    pub state: i32,
    /// Required only for CONSUMED; must be a different service session address.
    #[prost(message, optional, tag = "7")]
    pub result_session: ::core::option::Option<SessionAddress>,
    /// Required only for FAILED.
    #[prost(message, optional, tag = "8")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadHistoryStatus {}
/// Coalesced read-only filesystem refresh, no input execution. Returns a job ID/status.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRefreshHistory {}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadHistoryJob {
    #[prost(string, tag = "1")]
    pub job_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHistoryStatus {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(bool, tag = "3")]
    pub first_loading: bool,
    #[prost(bool, tag = "4")]
    pub refreshing: bool,
    #[prost(bool, tag = "5")]
    pub truncated: bool,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
    #[prost(message, optional, tag = "7")]
    pub marks_error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHistoryRefreshJob {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DesktopManagementJobState", tag = "4")]
    pub state: i32,
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadAttention {
    #[prost(string, optional, tag = "1")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
    #[prost(bool, tag = "3")]
    pub include_handled: bool,
    #[prost(message, optional, tag = "4")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
/// Epoch + catalog revision required; 1..200 unique notice IDs. Acknowledgement only
/// marks notices handled; it cannot resolve native approvals/questions or stop work.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAcknowledgeAttention {
    #[prost(uint64, tag = "1")]
    pub expected_revision: u64,
    #[prost(string, repeated, tag = "2")]
    pub ids: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "3")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopWezTermLocation {
    #[prost(uint64, tag = "1")]
    pub pane: u64,
    #[prost(uint64, optional, tag = "2")]
    pub window: ::core::option::Option<u64>,
    #[prost(uint64, optional, tag = "3")]
    pub tab: ::core::option::Option<u64>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopNoticeLocation {
    #[prost(oneof = "desktop_notice_location::Location", tags = "1, 2")]
    pub location: ::core::option::Option<desktop_notice_location::Location>,
}
/// Nested message and enum types in `DesktopNoticeLocation`.
pub mod desktop_notice_location {
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Location {
        #[prost(message, tag = "1")]
        Wezterm(super::DesktopWezTermLocation),
        #[prost(enumeration = "super::DesktopNoticeLocationKind", tag = "2")]
        Other(i32),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAttentionNotice {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(enumeration = "DesktopAttentionKind", tag = "3")]
    pub kind: i32,
    #[prost(string, optional, tag = "4")]
    pub agent: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, tag = "5")]
    pub summary: ::prost::alloc::string::String,
    #[prost(string, tag = "6")]
    pub cwd: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "7")]
    pub location: ::core::option::Option<DesktopNoticeLocation>,
    #[prost(int64, tag = "8")]
    pub at_ms: i64,
    /// Notification delivery and jump errors stay in each client, never shared here.
    #[prost(bool, tag = "9")]
    pub handled: bool,
}
/// Cursor binds identity/revision/filter. Max 200 notices plus encoded byte budget.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopAttentionPage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, repeated, tag = "3")]
    pub notices: ::prost::alloc::vec::Vec<DesktopAttentionNotice>,
    #[prost(string, optional, tag = "4")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
}
/// At most 8 subscriptions per connection, each with 1..64 unique resources.
/// Authorization is checked for every resource at registration and publication.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopSubscriptionRequest {
    #[prost(oneof = "desktop_subscription_request::Operation", tags = "1, 2")]
    pub operation: ::core::option::Option<desktop_subscription_request::Operation>,
}
/// Nested message and enum types in `DesktopSubscriptionRequest`.
pub mod desktop_subscription_request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Subscribe(super::DesktopSubscribe),
        #[prost(message, tag = "2")]
        Unsubscribe(super::DesktopUnsubscribe),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopSubscribe {
    #[prost(string, tag = "1")]
    pub subscription_id: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "2")]
    pub resources: ::prost::alloc::vec::Vec<DesktopResourceKey>,
    /// Host-wide publication cursor, NOT a resource's own revision. Omit for new stream.
    /// Old epoch/outside bounded replay window requires explicit invalidation, no silent gap.
    #[prost(message, optional, tag = "3")]
    pub after: ::core::option::Option<DesktopPublicationCursor>,
    #[prost(message, optional, tag = "4")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPublicationCursor {
    #[prost(string, tag = "1")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopUnsubscribe {
    #[prost(string, tag = "1")]
    pub subscription_id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionResource {
    #[prost(message, optional, tag = "1")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(enumeration = "DesktopSessionResourceKind", tag = "2")]
    pub resource: i32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResourceKey {
    #[prost(oneof = "desktop_resource_key::Kind", tags = "1, 2, 3, 4, 5, 6")]
    pub kind: ::core::option::Option<desktop_resource_key::Kind>,
}
/// Nested message and enum types in `DesktopResourceKey`.
pub mod desktop_resource_key {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Kind {
        #[prost(enumeration = "super::DesktopGlobalResource", tag = "1")]
        Global(i32),
        #[prost(message, tag = "2")]
        Session(super::DesktopSessionResource),
        #[prost(enumeration = "super::Provider", tag = "3")]
        Models(i32),
        #[prost(string, tag = "4")]
        DeferredFork(::prost::alloc::string::String),
        /// Owner + explicit authorized pairing ID. No general broadcast of pairing credentials.
        #[prost(string, tag = "5")]
        Pairing(::prost::alloc::string::String),
        #[prost(enumeration = "super::Provider", tag = "6")]
        AccountUsage(i32),
    }
}
/// Registration and revision baseline are atomic. Client registers before reading
/// resources, and re-reads any page invalidated during the read.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSubscriptionReady {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub subscription_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResourceChange {
    #[prost(message, optional, tag = "1")]
    pub key: ::core::option::Option<DesktopResourceKey>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
}
/// Bounded invalidation delta, not truncated content: 1..64 unique keys, <=64 KiB encoded.
/// Chain from_revision must equal the receiver's last publication cursor. Resource
/// revisions are independent. Client marks affected resources stale and re-reads them.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopResourceChanges {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub subscription_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub from_revision: u64,
    #[prost(uint64, tag = "4")]
    pub to_revision: u64,
    #[prost(message, repeated, tag = "5")]
    pub changes: ::prost::alloc::vec::Vec<DesktopResourceChange>,
}
/// Sent for gaps, backpressure, authorization changes or unavailable replay. Client must
/// discard synchronization claim and resubscribe/read; socket close has the same effect.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSubscriptionInvalidated {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub subscription_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(string, tag = "4")]
    pub reason: ::prost::alloc::string::String,
}
/// All operations owner-only; mutations also require epoch. Enabling remote uses the
/// revisioned HostSettings patch, never disables local IPC or stops the Host.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRemoteRequest {
    #[prost(
        oneof = "desktop_remote_request::Operation",
        tags = "1, 2, 3, 4, 5, 6, 7, 8"
    )]
    pub operation: ::core::option::Option<desktop_remote_request::Operation>,
}
/// Nested message and enum types in `DesktopRemoteRequest`.
pub mod desktop_remote_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        ReadStatus(super::DesktopReadRemoteStatus),
        #[prost(message, tag = "2")]
        ReadDevices(super::DesktopReadDevices),
        #[prost(message, tag = "3")]
        RevokeDevice(super::DesktopRevokeDevice),
        #[prost(message, tag = "4")]
        RenameDevice(super::DesktopRenameDevice),
        #[prost(message, tag = "5")]
        SetDeviceRole(super::DesktopSetDeviceRole),
        #[prost(message, tag = "6")]
        StartPairing(super::DesktopStartPairing),
        #[prost(message, tag = "7")]
        ReadPairing(super::DesktopReadPairing),
        #[prost(message, tag = "8")]
        CancelPairing(super::DesktopCancelPairing),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadRemoteStatus {}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadDevices {
    #[prost(string, optional, tag = "1")]
    pub cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint32, tag = "2")]
    pub limit: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRevokeDevice {
    #[prost(string, tag = "1")]
    pub device_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopRenameDevice {
    #[prost(string, tag = "1")]
    pub device_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    /// Absent explicitly resets the alias; device metadata/name remains independent.
    #[prost(string, optional, tag = "3")]
    pub display_name: ::core::option::Option<::prost::alloc::string::String>,
}
/// Host enforces last-owner protection, online authorization changes and local recovery.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetDeviceRole {
    #[prost(string, tag = "1")]
    pub device_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
    #[prost(enumeration = "DeviceRole", tag = "3")]
    pub role: i32,
}
/// Role binds the issued token/payload; profile never grants owner privileges.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopStartPairing {
    /// Absent: decide from the device store when issuing the token.
    #[prost(enumeration = "DeviceRole", optional, tag = "1")]
    pub role: ::core::option::Option<i32>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadPairing {
    #[prost(string, tag = "1")]
    pub pairing_id: ::prost::alloc::string::String,
}
/// Only explicitly addressed and authorized flow; disconnect does not cancel other flows.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCancelPairing {
    #[prost(string, tag = "1")]
    pub pairing_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub expected_revision: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopManagedDevice {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "3")]
    pub display_name: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, tag = "4")]
    pub model: ::prost::alloc::string::String,
    /// Public SPKI/base64url; full authentication never relies on a short display hint.
    #[prost(string, tag = "5")]
    pub public_key: ::prost::alloc::string::String,
    #[prost(enumeration = "DeviceRole", tag = "6")]
    pub role: i32,
    #[prost(enumeration = "DesktopManagedDeviceKind", tag = "7")]
    pub kind: i32,
    #[prost(uint64, tag = "8")]
    pub paired_at: u64,
    #[prost(uint64, optional, tag = "9")]
    pub last_connected_at: ::core::option::Option<u64>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopDevicePage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(message, repeated, tag = "3")]
    pub devices: ::prost::alloc::vec::Vec<DesktopManagedDevice>,
    #[prost(string, optional, tag = "4")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "5")]
    pub error: ::core::option::Option<Failure>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopRemoteStatus {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(uint64, tag = "2")]
    pub revision: u64,
    #[prost(bool, tag = "3")]
    pub enabled: bool,
    /// What the remote side last could not do, in any listener state: revoke_not_saved (removed
    /// for this run, back after a restart), rename_not_saved, device_not_paired (renamed phone
    /// gone), pairing_not_saved (the
    /// code is spent), reconnect_not_saved; message is English. Cleared when remote control is
    /// turned on or off, a pairing starts, a device change is asked, or a remote
    /// configuration is saved.
    #[prost(message, optional, tag = "9")]
    pub last_error: ::core::option::Option<Failure>,
    #[prost(message, optional, tag = "10")]
    pub peer: ::core::option::Option<DesktopPeerStatus>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerIdentityBinding {
    #[prost(string, tag = "1")]
    pub host_id: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "2")]
    pub host_public_key: ::prost::alloc::vec::Vec<u8>,
    #[prost(bytes = "vec", tag = "3")]
    pub endpoint_id: ::prost::alloc::vec::Vec<u8>,
    #[prost(uint64, tag = "4")]
    pub revision: u64,
    #[prost(bytes = "vec", tag = "5")]
    pub signature: ::prost::alloc::vec::Vec<u8>,
}
/// Public endpoint status. Never includes an invitation or a private key.
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopPeerStatus {
    #[prost(enumeration = "DesktopListenerState", tag = "1")]
    pub state: i32,
    #[prost(string, optional, tag = "2")]
    pub bound_address: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bytes = "vec", tag = "3")]
    pub endpoint_id: ::prost::alloc::vec::Vec<u8>,
    #[prost(message, repeated, tag = "4")]
    pub direct_addresses: ::prost::alloc::vec::Vec<PeerDirectAddress>,
    #[prost(string, repeated, tag = "5")]
    pub relay_urls: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
}
/// Returned only to an authorized owner of this explicit flow. Never general session data.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPairingSnapshot {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(enumeration = "DeviceRole", tag = "4")]
    pub role: i32,
    #[prost(enumeration = "DesktopPairingState", tag = "5")]
    pub state: i32,
    /// Secret, SHOWING only. No normal logging of payload, pairing codes or relay credentials.
    #[prost(string, optional, tag = "6")]
    pub payload: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(int64, optional, tag = "7")]
    pub expires_at_ms: ::core::option::Option<i64>,
    #[prost(string, optional, tag = "8")]
    pub device_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "9")]
    pub device_name: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "10")]
    pub device_model: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "11")]
    pub error: ::core::option::Option<Failure>,
}
/// Owner only, every operation requires the epoch. A manager (desktop or host-cli) takes a
/// lease before an upgrade or restart: the Host closes admission to new execution and, idle
/// (or the caller explicitly chose to cancel running work), grants it for 30 s. Commit makes
/// the Host shut itself down and is irreversible; an uncommitted lease expires or is cancelled
/// and admission reopens. A lease from another run or an earlier grant stops nothing.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopMaintenanceRequest {
    #[prost(oneof = "desktop_maintenance_request::Operation", tags = "1, 2, 3, 4")]
    pub operation: ::core::option::Option<desktop_maintenance_request::Operation>,
}
/// Nested message and enum types in `DesktopMaintenanceRequest`.
pub mod desktop_maintenance_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        PrepareShutdown(super::DesktopPrepareShutdown),
        #[prost(message, tag = "2")]
        CancelMaintenance(super::DesktopCancelMaintenance),
        #[prost(message, tag = "3")]
        CommitShutdown(super::DesktopCommitShutdown),
        /// Like commit_shutdown, but the Host exits so its service manager starts it again. Only a
        /// supervised Host accepts it (failure code not_supervised, lease kept); a foreground
        /// `serve` has nobody to start it again.
        #[prost(message, tag = "4")]
        CommitRestart(super::DesktopCommitShutdown),
    }
}
/// Owner only. The Host's own OS service registration; a Host not run under a service manager
/// (a foreground `serve`) fails every operation with not_supervised. Both answer with
/// DesktopAutoStart, the value now in force. Setting requires the epoch.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopServiceRequest {
    #[prost(oneof = "desktop_service_request::Operation", tags = "1, 2")]
    pub operation: ::core::option::Option<desktop_service_request::Operation>,
}
/// Nested message and enum types in `DesktopServiceRequest`.
pub mod desktop_service_request {
    #[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        ReadAutoStart(super::DesktopReadAutoStart),
        #[prost(message, tag = "2")]
        SetAutoStart(super::DesktopSetAutoStart),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadAutoStart {}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSetAutoStart {
    #[prost(bool, tag = "1")]
    pub enabled: bool,
}
/// Whether the service manager starts the Host at login.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAutoStart {
    #[prost(bool, tag = "1")]
    pub enabled: bool,
}
/// Unset means the Host must be idle: running, queued or approval-pending work refuses the
/// lease. Cancelling running work is an explicit user choice, never an upgrade precheck.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPrepareShutdown {
    #[prost(bool, tag = "1")]
    pub cancel_running: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCancelMaintenance {
    /// Secret lease token; never logged.
    #[prost(string, tag = "1")]
    pub token: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCommitShutdown {
    #[prost(string, tag = "1")]
    pub token: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub generation: u64,
}
/// Staging belongs to the authenticated principal/epoch, never a client filesystem path.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAttachmentRequest {
    #[prost(oneof = "desktop_attachment_request::Operation", tags = "1, 2, 3, 4")]
    pub operation: ::core::option::Option<desktop_attachment_request::Operation>,
}
/// Nested message and enum types in `DesktopAttachmentRequest`.
pub mod desktop_attachment_request {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        ReadCapabilities(super::DesktopReadAttachmentCapabilities),
        #[prost(message, tag = "2")]
        Put(super::attachment_request::Put),
        #[prost(message, tag = "3")]
        Delete(super::attachment_request::Delete),
        #[prost(message, tag = "4")]
        Begin(super::DesktopAttachmentBegin),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadAttachmentCapabilities {}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAttachmentUploadResult {
    #[prost(string, tag = "1")]
    pub attachment_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub next_offset: u64,
    /// Presence means fully validated, complete upload. ID/bytes must match response.
    #[prost(message, optional, tag = "3")]
    pub photo: ::core::option::Option<Photo>,
}
/// Facts from Host, not client filesystem guesses. No environment path roots are exposed.
/// Terminal location/capability describes the Host machine, never the client's terminal.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopSessionPresentation {
    #[prost(enumeration = "SessionKind", tag = "1")]
    pub kind: i32,
    #[prost(message, optional, tag = "2")]
    pub location: ::core::option::Option<DesktopNoticeLocation>,
    #[prost(int64, optional, tag = "3")]
    pub live_since_ms: ::core::option::Option<i64>,
    #[prost(enumeration = "ProjectAvailability", tag = "4")]
    pub cwd_availability: i32,
    #[prost(enumeration = "DesktopDirectoryClass", tag = "5")]
    pub directory_class: i32,
    #[prost(bool, tag = "6")]
    pub host_terminal_available: bool,
    #[prost(bool, tag = "7")]
    pub started: bool,
    #[prost(bool, tag = "8")]
    pub closed: bool,
    #[prost(bool, tag = "9")]
    pub ended: bool,
    #[prost(bool, tag = "10")]
    pub elsewhere: bool,
    #[prost(bool, tag = "11")]
    pub forked: bool,
    #[prost(bool, tag = "12")]
    pub fork_offer: bool,
    #[prost(bool, tag = "13")]
    pub replying: bool,
}
/// Explicit staging initialization: Put with an empty chunk remains invalid.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopAttachmentBegin {
    #[prost(string, tag = "1")]
    pub upload_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub media_type: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub bytes: u64,
    #[prost(string, tag = "4")]
    pub sha256: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResourceTransfer {
    #[prost(oneof = "desktop_resource_transfer::Operation", tags = "1, 2")]
    pub operation: ::core::option::Option<desktop_resource_transfer::Operation>,
}
/// Nested message and enum types in `DesktopResourceTransfer`.
pub mod desktop_resource_transfer {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Operation {
        #[prost(message, tag = "1")]
        Prepare(super::DesktopPrepareTransfer),
        #[prost(message, tag = "2")]
        Cancel(super::DesktopCancelTransfer),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPrepareTransfer {
    #[prost(string, tag = "1")]
    pub transfer_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "2")]
    pub offset: u64,
    #[prost(uint64, tag = "3")]
    pub length: u64,
    #[prost(oneof = "desktop_prepare_transfer::Resource", tags = "4, 5")]
    pub resource: ::core::option::Option<desktop_prepare_transfer::Resource>,
}
/// Nested message and enum types in `DesktopPrepareTransfer`.
pub mod desktop_prepare_transfer {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Resource {
        #[prost(message, tag = "4")]
        Upload(super::DesktopTransferUpload),
        #[prost(message, tag = "5")]
        Image(super::DesktopReadImage),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopTransferUpload {
    #[prost(string, tag = "1")]
    pub upload_id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub media_type: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub total_bytes: u64,
    #[prost(bytes = "vec", tag = "4")]
    pub sha256: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopCancelTransfer {
    #[prost(string, tag = "1")]
    pub transfer_id: ::prost::alloc::string::String,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopReadHostMetrics {}
/// Resource metrics of the Host process itself (excluding managed Agent child processes).
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopProcessMetrics {
    #[prost(uint32, tag = "1")]
    pub pid: u32,
    /// CPU usage in tenths of a percent (e.g. 125 = 12.5%). Absent on the initial baseline sample.
    #[prost(uint32, optional, tag = "2")]
    pub cpu_percent_x10: ::core::option::Option<u32>,
    #[prost(uint64, tag = "3")]
    pub memory_bytes: u64,
    #[prost(uint64, tag = "4")]
    pub uptime_secs: u64,
}
/// Machine-wide resource overview where the Host runs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopMachineMetrics {
    /// CPU usage in tenths of a percent (e.g. 342 = 34.2%). Absent on the initial baseline sample.
    #[prost(uint32, optional, tag = "1")]
    pub cpu_percent_x10: ::core::option::Option<u32>,
    #[prost(uint32, tag = "2")]
    pub cpu_cores: u32,
    #[prost(uint64, tag = "3")]
    pub memory_used_bytes: u64,
    #[prost(uint64, tag = "4")]
    pub memory_total_bytes: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopHostMetrics {
    #[prost(int64, tag = "1")]
    pub sampled_at_ms: i64,
    #[prost(message, optional, tag = "2")]
    pub process: ::core::option::Option<DesktopProcessMetrics>,
    #[prost(message, optional, tag = "3")]
    pub machine: ::core::option::Option<DesktopMachineMetrics>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum SubmitMode {
    Unspecified = 0,
    Send = 1,
    Enqueue = 2,
    Steer = 3,
}
impl SubmitMode {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "SUBMIT_MODE_UNSPECIFIED",
            Self::Send => "SUBMIT_MODE_SEND",
            Self::Enqueue => "SUBMIT_MODE_ENQUEUE",
            Self::Steer => "SUBMIT_MODE_STEER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "SUBMIT_MODE_UNSPECIFIED" => Some(Self::Unspecified),
            "SUBMIT_MODE_SEND" => Some(Self::Send),
            "SUBMIT_MODE_ENQUEUE" => Some(Self::Enqueue),
            "SUBMIT_MODE_STEER" => Some(Self::Steer),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopHistorySessionFilter {
    Unspecified = 0,
    All = 1,
    NeedsInput = 2,
    ToReview = 3,
    Running = 4,
    Done = 5,
    Archived = 6,
}
impl DesktopHistorySessionFilter {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_HISTORY_SESSION_FILTER_UNSPECIFIED",
            Self::All => "DESKTOP_HISTORY_SESSION_FILTER_ALL",
            Self::NeedsInput => "DESKTOP_HISTORY_SESSION_FILTER_NEEDS_INPUT",
            Self::ToReview => "DESKTOP_HISTORY_SESSION_FILTER_TO_REVIEW",
            Self::Running => "DESKTOP_HISTORY_SESSION_FILTER_RUNNING",
            Self::Done => "DESKTOP_HISTORY_SESSION_FILTER_DONE",
            Self::Archived => "DESKTOP_HISTORY_SESSION_FILTER_ARCHIVED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_HISTORY_SESSION_FILTER_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_HISTORY_SESSION_FILTER_ALL" => Some(Self::All),
            "DESKTOP_HISTORY_SESSION_FILTER_NEEDS_INPUT" => Some(Self::NeedsInput),
            "DESKTOP_HISTORY_SESSION_FILTER_TO_REVIEW" => Some(Self::ToReview),
            "DESKTOP_HISTORY_SESSION_FILTER_RUNNING" => Some(Self::Running),
            "DESKTOP_HISTORY_SESSION_FILTER_DONE" => Some(Self::Done),
            "DESKTOP_HISTORY_SESSION_FILTER_ARCHIVED" => Some(Self::Archived),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ProjectAvailability {
    Unspecified = 0,
    Checking = 1,
    Available = 2,
    Missing = 3,
    Inaccessible = 4,
}
impl ProjectAvailability {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PROJECT_AVAILABILITY_UNSPECIFIED",
            Self::Checking => "PROJECT_AVAILABILITY_CHECKING",
            Self::Available => "PROJECT_AVAILABILITY_AVAILABLE",
            Self::Missing => "PROJECT_AVAILABILITY_MISSING",
            Self::Inaccessible => "PROJECT_AVAILABILITY_INACCESSIBLE",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PROJECT_AVAILABILITY_UNSPECIFIED" => Some(Self::Unspecified),
            "PROJECT_AVAILABILITY_CHECKING" => Some(Self::Checking),
            "PROJECT_AVAILABILITY_AVAILABLE" => Some(Self::Available),
            "PROJECT_AVAILABILITY_MISSING" => Some(Self::Missing),
            "PROJECT_AVAILABILITY_INACCESSIBLE" => Some(Self::Inaccessible),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopAttentionKind {
    Unspecified = 0,
    Approval = 1,
    Input = 2,
    Completed = 3,
    Failed = 4,
}
impl DesktopAttentionKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_ATTENTION_KIND_UNSPECIFIED",
            Self::Approval => "DESKTOP_ATTENTION_KIND_APPROVAL",
            Self::Input => "DESKTOP_ATTENTION_KIND_INPUT",
            Self::Completed => "DESKTOP_ATTENTION_KIND_COMPLETED",
            Self::Failed => "DESKTOP_ATTENTION_KIND_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_ATTENTION_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_ATTENTION_KIND_APPROVAL" => Some(Self::Approval),
            "DESKTOP_ATTENTION_KIND_INPUT" => Some(Self::Input),
            "DESKTOP_ATTENTION_KIND_COMPLETED" => Some(Self::Completed),
            "DESKTOP_ATTENTION_KIND_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum ModelDiscoveryState {
    Unspecified = 0,
    Loading = 1,
    Ready = 2,
    Failed = 3,
}
impl ModelDiscoveryState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "MODEL_DISCOVERY_STATE_UNSPECIFIED",
            Self::Loading => "MODEL_DISCOVERY_STATE_LOADING",
            Self::Ready => "MODEL_DISCOVERY_STATE_READY",
            Self::Failed => "MODEL_DISCOVERY_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "MODEL_DISCOVERY_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "MODEL_DISCOVERY_STATE_LOADING" => Some(Self::Loading),
            "MODEL_DISCOVERY_STATE_READY" => Some(Self::Ready),
            "MODEL_DISCOVERY_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopWorktreeRecordState {
    Unspecified = 0,
    Creating = 1,
    Ready = 2,
    Removed = 3,
}
impl DesktopWorktreeRecordState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_WORKTREE_RECORD_STATE_UNSPECIFIED",
            Self::Creating => "DESKTOP_WORKTREE_RECORD_STATE_CREATING",
            Self::Ready => "DESKTOP_WORKTREE_RECORD_STATE_READY",
            Self::Removed => "DESKTOP_WORKTREE_RECORD_STATE_REMOVED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_WORKTREE_RECORD_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_WORKTREE_RECORD_STATE_CREATING" => Some(Self::Creating),
            "DESKTOP_WORKTREE_RECORD_STATE_READY" => Some(Self::Ready),
            "DESKTOP_WORKTREE_RECORD_STATE_REMOVED" => Some(Self::Removed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopSessionWorktreeState {
    Unspecified = 0,
    Creating = 1,
    Ready = 2,
    Failed = 3,
    NotUsed = 4,
}
impl DesktopSessionWorktreeState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_SESSION_WORKTREE_STATE_UNSPECIFIED",
            Self::Creating => "DESKTOP_SESSION_WORKTREE_STATE_CREATING",
            Self::Ready => "DESKTOP_SESSION_WORKTREE_STATE_READY",
            Self::Failed => "DESKTOP_SESSION_WORKTREE_STATE_FAILED",
            Self::NotUsed => "DESKTOP_SESSION_WORKTREE_STATE_NOT_USED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_SESSION_WORKTREE_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_SESSION_WORKTREE_STATE_CREATING" => Some(Self::Creating),
            "DESKTOP_SESSION_WORKTREE_STATE_READY" => Some(Self::Ready),
            "DESKTOP_SESSION_WORKTREE_STATE_FAILED" => Some(Self::Failed),
            "DESKTOP_SESSION_WORKTREE_STATE_NOT_USED" => Some(Self::NotUsed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopWorktreeJobKind {
    Unspecified = 0,
    Check = 1,
    Remove = 2,
}
impl DesktopWorktreeJobKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_WORKTREE_JOB_KIND_UNSPECIFIED",
            Self::Check => "DESKTOP_WORKTREE_JOB_KIND_CHECK",
            Self::Remove => "DESKTOP_WORKTREE_JOB_KIND_REMOVE",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_WORKTREE_JOB_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_WORKTREE_JOB_KIND_CHECK" => Some(Self::Check),
            "DESKTOP_WORKTREE_JOB_KIND_REMOVE" => Some(Self::Remove),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopManagementJobState {
    Unspecified = 0,
    Queued = 1,
    Running = 2,
    Succeeded = 3,
    Rejected = 4,
    Failed = 5,
}
impl DesktopManagementJobState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_MANAGEMENT_JOB_STATE_UNSPECIFIED",
            Self::Queued => "DESKTOP_MANAGEMENT_JOB_STATE_QUEUED",
            Self::Running => "DESKTOP_MANAGEMENT_JOB_STATE_RUNNING",
            Self::Succeeded => "DESKTOP_MANAGEMENT_JOB_STATE_SUCCEEDED",
            Self::Rejected => "DESKTOP_MANAGEMENT_JOB_STATE_REJECTED",
            Self::Failed => "DESKTOP_MANAGEMENT_JOB_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_MANAGEMENT_JOB_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_MANAGEMENT_JOB_STATE_QUEUED" => Some(Self::Queued),
            "DESKTOP_MANAGEMENT_JOB_STATE_RUNNING" => Some(Self::Running),
            "DESKTOP_MANAGEMENT_JOB_STATE_SUCCEEDED" => Some(Self::Succeeded),
            "DESKTOP_MANAGEMENT_JOB_STATE_REJECTED" => Some(Self::Rejected),
            "DESKTOP_MANAGEMENT_JOB_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
/// Resolved client language, never the Host machine's system-language preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopClientLocale {
    Unspecified = 0,
    Chinese = 1,
    English = 2,
}
impl DesktopClientLocale {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_CLIENT_LOCALE_UNSPECIFIED",
            Self::Chinese => "DESKTOP_CLIENT_LOCALE_CHINESE",
            Self::English => "DESKTOP_CLIENT_LOCALE_ENGLISH",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_CLIENT_LOCALE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_CLIENT_LOCALE_CHINESE" => Some(Self::Chinese),
            "DESKTOP_CLIENT_LOCALE_ENGLISH" => Some(Self::English),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopRuntimeSource {
    Unspecified = 0,
    Custom = 1,
    Cached = 2,
    Path = 3,
    Installed = 4,
    Desktop = 5,
}
impl DesktopRuntimeSource {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_RUNTIME_SOURCE_UNSPECIFIED",
            Self::Custom => "DESKTOP_RUNTIME_SOURCE_CUSTOM",
            Self::Cached => "DESKTOP_RUNTIME_SOURCE_CACHED",
            Self::Path => "DESKTOP_RUNTIME_SOURCE_PATH",
            Self::Installed => "DESKTOP_RUNTIME_SOURCE_INSTALLED",
            Self::Desktop => "DESKTOP_RUNTIME_SOURCE_DESKTOP",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_RUNTIME_SOURCE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_RUNTIME_SOURCE_CUSTOM" => Some(Self::Custom),
            "DESKTOP_RUNTIME_SOURCE_CACHED" => Some(Self::Cached),
            "DESKTOP_RUNTIME_SOURCE_PATH" => Some(Self::Path),
            "DESKTOP_RUNTIME_SOURCE_INSTALLED" => Some(Self::Installed),
            "DESKTOP_RUNTIME_SOURCE_DESKTOP" => Some(Self::Desktop),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopLoginEnvironmentState {
    Unspecified = 0,
    Pending = 1,
    Ready = 2,
    Fallback = 3,
}
impl DesktopLoginEnvironmentState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_LOGIN_ENVIRONMENT_STATE_UNSPECIFIED",
            Self::Pending => "DESKTOP_LOGIN_ENVIRONMENT_STATE_PENDING",
            Self::Ready => "DESKTOP_LOGIN_ENVIRONMENT_STATE_READY",
            Self::Fallback => "DESKTOP_LOGIN_ENVIRONMENT_STATE_FALLBACK",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_LOGIN_ENVIRONMENT_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_LOGIN_ENVIRONMENT_STATE_PENDING" => Some(Self::Pending),
            "DESKTOP_LOGIN_ENVIRONMENT_STATE_READY" => Some(Self::Ready),
            "DESKTOP_LOGIN_ENVIRONMENT_STATE_FALLBACK" => Some(Self::Fallback),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopHostTool {
    Unspecified = 0,
    Git = 1,
    Gh = 2,
    Ssh = 3,
}
impl DesktopHostTool {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_HOST_TOOL_UNSPECIFIED",
            Self::Git => "DESKTOP_HOST_TOOL_GIT",
            Self::Gh => "DESKTOP_HOST_TOOL_GH",
            Self::Ssh => "DESKTOP_HOST_TOOL_SSH",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_HOST_TOOL_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_HOST_TOOL_GIT" => Some(Self::Git),
            "DESKTOP_HOST_TOOL_GH" => Some(Self::Gh),
            "DESKTOP_HOST_TOOL_SSH" => Some(Self::Ssh),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopHostToolAuthState {
    Unspecified = 0,
    NotApplicable = 1,
    Authenticated = 2,
    Unauthenticated = 3,
}
impl DesktopHostToolAuthState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_HOST_TOOL_AUTH_STATE_UNSPECIFIED",
            Self::NotApplicable => "DESKTOP_HOST_TOOL_AUTH_STATE_NOT_APPLICABLE",
            Self::Authenticated => "DESKTOP_HOST_TOOL_AUTH_STATE_AUTHENTICATED",
            Self::Unauthenticated => "DESKTOP_HOST_TOOL_AUTH_STATE_UNAUTHENTICATED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_HOST_TOOL_AUTH_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_HOST_TOOL_AUTH_STATE_NOT_APPLICABLE" => Some(Self::NotApplicable),
            "DESKTOP_HOST_TOOL_AUTH_STATE_AUTHENTICATED" => Some(Self::Authenticated),
            "DESKTOP_HOST_TOOL_AUTH_STATE_UNAUTHENTICATED" => Some(Self::Unauthenticated),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopIntegrationAction {
    Unspecified = 0,
    Install = 1,
    Trust = 2,
    Remove = 3,
    TestForwarder = 4,
    RepairForwarder = 5,
}
impl DesktopIntegrationAction {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_INTEGRATION_ACTION_UNSPECIFIED",
            Self::Install => "DESKTOP_INTEGRATION_ACTION_INSTALL",
            Self::Trust => "DESKTOP_INTEGRATION_ACTION_TRUST",
            Self::Remove => "DESKTOP_INTEGRATION_ACTION_REMOVE",
            Self::TestForwarder => "DESKTOP_INTEGRATION_ACTION_TEST_FORWARDER",
            Self::RepairForwarder => "DESKTOP_INTEGRATION_ACTION_REPAIR_FORWARDER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_INTEGRATION_ACTION_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_INTEGRATION_ACTION_INSTALL" => Some(Self::Install),
            "DESKTOP_INTEGRATION_ACTION_TRUST" => Some(Self::Trust),
            "DESKTOP_INTEGRATION_ACTION_REMOVE" => Some(Self::Remove),
            "DESKTOP_INTEGRATION_ACTION_TEST_FORWARDER" => Some(Self::TestForwarder),
            "DESKTOP_INTEGRATION_ACTION_REPAIR_FORWARDER" => Some(Self::RepairForwarder),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopIntegrationState {
    Unspecified = 0,
    Missing = 1,
    Installed = 2,
    Outdated = 3,
    Unavailable = 4,
}
impl DesktopIntegrationState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_INTEGRATION_STATE_UNSPECIFIED",
            Self::Missing => "DESKTOP_INTEGRATION_STATE_MISSING",
            Self::Installed => "DESKTOP_INTEGRATION_STATE_INSTALLED",
            Self::Outdated => "DESKTOP_INTEGRATION_STATE_OUTDATED",
            Self::Unavailable => "DESKTOP_INTEGRATION_STATE_UNAVAILABLE",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_INTEGRATION_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_INTEGRATION_STATE_MISSING" => Some(Self::Missing),
            "DESKTOP_INTEGRATION_STATE_INSTALLED" => Some(Self::Installed),
            "DESKTOP_INTEGRATION_STATE_OUTDATED" => Some(Self::Outdated),
            "DESKTOP_INTEGRATION_STATE_UNAVAILABLE" => Some(Self::Unavailable),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopSubmissionDisposition {
    Unspecified = 0,
    Accepted = 1,
    Queued = 2,
}
impl DesktopSubmissionDisposition {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_SUBMISSION_DISPOSITION_UNSPECIFIED",
            Self::Accepted => "DESKTOP_SUBMISSION_DISPOSITION_ACCEPTED",
            Self::Queued => "DESKTOP_SUBMISSION_DISPOSITION_QUEUED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_SUBMISSION_DISPOSITION_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_SUBMISSION_DISPOSITION_ACCEPTED" => Some(Self::Accepted),
            "DESKTOP_SUBMISSION_DISPOSITION_QUEUED" => Some(Self::Queued),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopPreviewTextFormat {
    Unspecified = 0,
    Source = 1,
    Markdown = 2,
}
impl DesktopPreviewTextFormat {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_PREVIEW_TEXT_FORMAT_UNSPECIFIED",
            Self::Source => "DESKTOP_PREVIEW_TEXT_FORMAT_SOURCE",
            Self::Markdown => "DESKTOP_PREVIEW_TEXT_FORMAT_MARKDOWN",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_PREVIEW_TEXT_FORMAT_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_PREVIEW_TEXT_FORMAT_SOURCE" => Some(Self::Source),
            "DESKTOP_PREVIEW_TEXT_FORMAT_MARKDOWN" => Some(Self::Markdown),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopPreviewUnavailable {
    Unspecified = 0,
    Directory = 1,
    Binary = 2,
    Missing = 3,
}
impl DesktopPreviewUnavailable {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_PREVIEW_UNAVAILABLE_UNSPECIFIED",
            Self::Directory => "DESKTOP_PREVIEW_UNAVAILABLE_DIRECTORY",
            Self::Binary => "DESKTOP_PREVIEW_UNAVAILABLE_BINARY",
            Self::Missing => "DESKTOP_PREVIEW_UNAVAILABLE_MISSING",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_PREVIEW_UNAVAILABLE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_PREVIEW_UNAVAILABLE_DIRECTORY" => Some(Self::Directory),
            "DESKTOP_PREVIEW_UNAVAILABLE_BINARY" => Some(Self::Binary),
            "DESKTOP_PREVIEW_UNAVAILABLE_MISSING" => Some(Self::Missing),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopDeferredForkState {
    Unspecified = 0,
    Waiting = 1,
    Ready = 2,
    Cancelled = 3,
    Consumed = 4,
    Failed = 5,
}
impl DesktopDeferredForkState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_DEFERRED_FORK_STATE_UNSPECIFIED",
            Self::Waiting => "DESKTOP_DEFERRED_FORK_STATE_WAITING",
            Self::Ready => "DESKTOP_DEFERRED_FORK_STATE_READY",
            Self::Cancelled => "DESKTOP_DEFERRED_FORK_STATE_CANCELLED",
            Self::Consumed => "DESKTOP_DEFERRED_FORK_STATE_CONSUMED",
            Self::Failed => "DESKTOP_DEFERRED_FORK_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_DEFERRED_FORK_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_DEFERRED_FORK_STATE_WAITING" => Some(Self::Waiting),
            "DESKTOP_DEFERRED_FORK_STATE_READY" => Some(Self::Ready),
            "DESKTOP_DEFERRED_FORK_STATE_CANCELLED" => Some(Self::Cancelled),
            "DESKTOP_DEFERRED_FORK_STATE_CONSUMED" => Some(Self::Consumed),
            "DESKTOP_DEFERRED_FORK_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopNoticeLocationKind {
    Unspecified = 0,
    CodexApp = 1,
    Meerkat = 2,
    Terminal = 3,
    /// Claude's desktop app, which runs Claude Code for a session selected there.
    ClaudeDesktop = 4,
}
impl DesktopNoticeLocationKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_NOTICE_LOCATION_KIND_UNSPECIFIED",
            Self::CodexApp => "DESKTOP_NOTICE_LOCATION_KIND_CODEX_APP",
            Self::Meerkat => "DESKTOP_NOTICE_LOCATION_KIND_MEERKAT",
            Self::Terminal => "DESKTOP_NOTICE_LOCATION_KIND_TERMINAL",
            Self::ClaudeDesktop => "DESKTOP_NOTICE_LOCATION_KIND_CLAUDE_DESKTOP",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_NOTICE_LOCATION_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_NOTICE_LOCATION_KIND_CODEX_APP" => Some(Self::CodexApp),
            "DESKTOP_NOTICE_LOCATION_KIND_MEERKAT" => Some(Self::Meerkat),
            "DESKTOP_NOTICE_LOCATION_KIND_TERMINAL" => Some(Self::Terminal),
            "DESKTOP_NOTICE_LOCATION_KIND_CLAUDE_DESKTOP" => Some(Self::ClaudeDesktop),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopGlobalResource {
    Unspecified = 0,
    Root = 1,
    History = 2,
    Attention = 3,
    Projects = 4,
    Worktrees = 5,
    Runtimes = 6,
    Integrations = 7,
    Remote = 8,
    Devices = 9,
}
impl DesktopGlobalResource {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_GLOBAL_RESOURCE_UNSPECIFIED",
            Self::Root => "DESKTOP_GLOBAL_RESOURCE_ROOT",
            Self::History => "DESKTOP_GLOBAL_RESOURCE_HISTORY",
            Self::Attention => "DESKTOP_GLOBAL_RESOURCE_ATTENTION",
            Self::Projects => "DESKTOP_GLOBAL_RESOURCE_PROJECTS",
            Self::Worktrees => "DESKTOP_GLOBAL_RESOURCE_WORKTREES",
            Self::Runtimes => "DESKTOP_GLOBAL_RESOURCE_RUNTIMES",
            Self::Integrations => "DESKTOP_GLOBAL_RESOURCE_INTEGRATIONS",
            Self::Remote => "DESKTOP_GLOBAL_RESOURCE_REMOTE",
            Self::Devices => "DESKTOP_GLOBAL_RESOURCE_DEVICES",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_GLOBAL_RESOURCE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_GLOBAL_RESOURCE_ROOT" => Some(Self::Root),
            "DESKTOP_GLOBAL_RESOURCE_HISTORY" => Some(Self::History),
            "DESKTOP_GLOBAL_RESOURCE_ATTENTION" => Some(Self::Attention),
            "DESKTOP_GLOBAL_RESOURCE_PROJECTS" => Some(Self::Projects),
            "DESKTOP_GLOBAL_RESOURCE_WORKTREES" => Some(Self::Worktrees),
            "DESKTOP_GLOBAL_RESOURCE_RUNTIMES" => Some(Self::Runtimes),
            "DESKTOP_GLOBAL_RESOURCE_INTEGRATIONS" => Some(Self::Integrations),
            "DESKTOP_GLOBAL_RESOURCE_REMOTE" => Some(Self::Remote),
            "DESKTOP_GLOBAL_RESOURCE_DEVICES" => Some(Self::Devices),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopSessionResourceKind {
    Unspecified = 0,
    Conversation = 1,
    Queue = 2,
    Configuration = 3,
    Marks = 4,
    Inputs = 5,
    Worktree = 6,
}
impl DesktopSessionResourceKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_SESSION_RESOURCE_KIND_UNSPECIFIED",
            Self::Conversation => "DESKTOP_SESSION_RESOURCE_KIND_CONVERSATION",
            Self::Queue => "DESKTOP_SESSION_RESOURCE_KIND_QUEUE",
            Self::Configuration => "DESKTOP_SESSION_RESOURCE_KIND_CONFIGURATION",
            Self::Marks => "DESKTOP_SESSION_RESOURCE_KIND_MARKS",
            Self::Inputs => "DESKTOP_SESSION_RESOURCE_KIND_INPUTS",
            Self::Worktree => "DESKTOP_SESSION_RESOURCE_KIND_WORKTREE",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_SESSION_RESOURCE_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_SESSION_RESOURCE_KIND_CONVERSATION" => Some(Self::Conversation),
            "DESKTOP_SESSION_RESOURCE_KIND_QUEUE" => Some(Self::Queue),
            "DESKTOP_SESSION_RESOURCE_KIND_CONFIGURATION" => Some(Self::Configuration),
            "DESKTOP_SESSION_RESOURCE_KIND_MARKS" => Some(Self::Marks),
            "DESKTOP_SESSION_RESOURCE_KIND_INPUTS" => Some(Self::Inputs),
            "DESKTOP_SESSION_RESOURCE_KIND_WORKTREE" => Some(Self::Worktree),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopManagedDeviceKind {
    Unspecified = 0,
    Mobile = 1,
    Desktop = 2,
}
impl DesktopManagedDeviceKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_MANAGED_DEVICE_KIND_UNSPECIFIED",
            Self::Mobile => "DESKTOP_MANAGED_DEVICE_KIND_MOBILE",
            Self::Desktop => "DESKTOP_MANAGED_DEVICE_KIND_DESKTOP",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_MANAGED_DEVICE_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_MANAGED_DEVICE_KIND_MOBILE" => Some(Self::Mobile),
            "DESKTOP_MANAGED_DEVICE_KIND_DESKTOP" => Some(Self::Desktop),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopListenerState {
    Unspecified = 0,
    Off = 1,
    Listening = 2,
    Failed = 3,
}
impl DesktopListenerState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_LISTENER_STATE_UNSPECIFIED",
            Self::Off => "DESKTOP_LISTENER_STATE_OFF",
            Self::Listening => "DESKTOP_LISTENER_STATE_LISTENING",
            Self::Failed => "DESKTOP_LISTENER_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_LISTENER_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_LISTENER_STATE_OFF" => Some(Self::Off),
            "DESKTOP_LISTENER_STATE_LISTENING" => Some(Self::Listening),
            "DESKTOP_LISTENER_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopPairingState {
    Unspecified = 0,
    Showing = 1,
    Paired = 2,
    Cancelled = 3,
    Expired = 4,
    Failed = 5,
}
impl DesktopPairingState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_PAIRING_STATE_UNSPECIFIED",
            Self::Showing => "DESKTOP_PAIRING_STATE_SHOWING",
            Self::Paired => "DESKTOP_PAIRING_STATE_PAIRED",
            Self::Cancelled => "DESKTOP_PAIRING_STATE_CANCELLED",
            Self::Expired => "DESKTOP_PAIRING_STATE_EXPIRED",
            Self::Failed => "DESKTOP_PAIRING_STATE_FAILED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_PAIRING_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_PAIRING_STATE_SHOWING" => Some(Self::Showing),
            "DESKTOP_PAIRING_STATE_PAIRED" => Some(Self::Paired),
            "DESKTOP_PAIRING_STATE_CANCELLED" => Some(Self::Cancelled),
            "DESKTOP_PAIRING_STATE_EXPIRED" => Some(Self::Expired),
            "DESKTOP_PAIRING_STATE_FAILED" => Some(Self::Failed),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopDirectoryClass {
    Unspecified = 0,
    Project = 1,
    Documents = 2,
    Temporary = 3,
    Other = 4,
}
impl DesktopDirectoryClass {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_DIRECTORY_CLASS_UNSPECIFIED",
            Self::Project => "DESKTOP_DIRECTORY_CLASS_PROJECT",
            Self::Documents => "DESKTOP_DIRECTORY_CLASS_DOCUMENTS",
            Self::Temporary => "DESKTOP_DIRECTORY_CLASS_TEMPORARY",
            Self::Other => "DESKTOP_DIRECTORY_CLASS_OTHER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_DIRECTORY_CLASS_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_DIRECTORY_CLASS_PROJECT" => Some(Self::Project),
            "DESKTOP_DIRECTORY_CLASS_DOCUMENTS" => Some(Self::Documents),
            "DESKTOP_DIRECTORY_CLASS_TEMPORARY" => Some(Self::Temporary),
            "DESKTOP_DIRECTORY_CLASS_OTHER" => Some(Self::Other),
            _ => None,
        }
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopConversation {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(uint64, tag = "3")]
    pub revision: u64,
    #[prost(message, optional, tag = "4")]
    pub transcript: ::core::option::Option<DesktopTranscriptPage>,
    #[prost(message, repeated, tag = "5")]
    pub pending: ::prost::alloc::vec::Vec<DesktopPending>,
    #[prost(message, optional, tag = "6")]
    pub error: ::core::option::Option<Failure>,
    /// Independent of message paging; absent means currently hidden, not an empty task list.
    #[prost(message, optional, tag = "7")]
    pub plan: ::core::option::Option<Plan>,
    #[prost(bool, tag = "8")]
    pub reading: bool,
    #[prost(bool, tag = "9")]
    pub stale: bool,
    #[prost(string, optional, tag = "10")]
    pub pending_unavailable_reason: ::core::option::Option<
        ::prost::alloc::string::String,
    >,
    /// 正在运行、尚未结束的工具调用，按开始先后（最新在后）；随会话 revision 变化。
    #[prost(message, repeated, tag = "11")]
    pub in_flight: ::prost::alloc::vec::Vec<DesktopInFlightCall>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopInFlightCall {
    /// Agent 的调用 ID，在同时进行的调用之间唯一。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopInFlightKind", tag = "2")]
    pub kind: i32,
    #[prost(string, tag = "3")]
    pub target: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopTranscriptPage {
    /// 正文消息的绝对 index；不同于旧 Item 的消息/活动混合 index。
    #[prost(uint64, tag = "1")]
    pub start: u64,
    /// 至多 200 条，仍受编码字节预算约束；每条正文原样保留。
    #[prost(message, repeated, tag = "2")]
    pub messages: ::prost::alloc::vec::Vec<Message>,
    #[prost(message, repeated, tag = "3")]
    pub activities: ::prost::alloc::vec::Vec<DesktopActivity>,
    #[prost(message, repeated, tag = "4")]
    pub usage: ::prost::alloc::vec::Vec<DesktopTurnUsage>,
    /// 有更早消息时为 start（且大于 0），下一次读取使用 before=start。
    #[prost(uint64, optional, tag = "5")]
    pub previous_before: ::core::option::Option<u64>,
    #[prost(string, optional, tag = "6")]
    pub warning: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "7")]
    pub context_window: ::core::option::Option<DesktopContextWindow>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopContextWindow {
    #[prost(uint64, tag = "1")]
    pub used: u64,
    #[prost(uint64, tag = "2")]
    pub capacity: u64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopActivity {
    /// 这批活动发生在前 after 条正文消息之后，位于本页 \[start,end\] 内。
    #[prost(uint64, tag = "1")]
    pub after: u64,
    #[prost(message, repeated, tag = "2")]
    pub steps: ::prost::alloc::vec::Vec<DesktopActivityStep>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopActivityStep {
    /// 未知 kind 的展示兜底，不得为空。
    #[prost(string, tag = "1")]
    pub summary: ::prost::alloc::string::String,
    #[prost(oneof = "desktop_activity_step::Kind", tags = "10, 11, 12, 13")]
    pub kind: ::core::option::Option<desktop_activity_step::Kind>,
}
/// Nested message and enum types in `DesktopActivityStep`.
pub mod desktop_activity_step {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "10")]
        File(super::FileChange),
        #[prost(message, tag = "11")]
        Command(super::Command),
        #[prost(message, tag = "12")]
        Subagent(super::Subagent),
        #[prost(message, tag = "13")]
        Tool(super::DesktopToolCall),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopToolCall {
    /// Host 分配的资源 ID，不能跨 turn/attempt 复用原生局部编号。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub input: ::prost::alloc::string::String,
    /// 不带表示尚无输出；带空串表示确实收到空输出。不能据此推断完成。
    #[prost(string, optional, tag = "4")]
    pub output: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(enumeration = "DesktopToolState", tag = "5")]
    pub state: i32,
    #[prost(bool, tag = "6")]
    pub output_truncated: bool,
    /// 可继续读取时的 opaque cursor；不能自行从输出长度重建。
    #[prost(string, optional, tag = "7")]
    pub output_cursor: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "8")]
    pub native_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(string, optional, tag = "9")]
    pub native_turn_id: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopTokens {
    #[prost(uint64, tag = "1")]
    pub input: u64,
    #[prost(uint64, tag = "2")]
    pub cache_read: u64,
    #[prost(uint64, tag = "3")]
    pub cache_write: u64,
    #[prost(uint64, tag = "4")]
    pub output: u64,
    #[prost(uint64, tag = "5")]
    pub reasoning: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopTurnUsage {
    #[prost(uint64, tag = "1")]
    pub after: u64,
    #[prost(string, optional, tag = "2")]
    pub native_turn_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint64, optional, tag = "3")]
    pub duration_ms: ::core::option::Option<u64>,
    /// 不带表示未知，不能构造零 token 作为替代。usage 不代表执行终态。
    #[prost(message, optional, tag = "4")]
    pub tokens: ::core::option::Option<DesktopTokens>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopApprovalChoice {
    /// Host 提供的 opaque 选择 ID，绑定 pending/session/attempt，不是任意 Harness RPC。
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub label: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub detail: ::prost::alloc::string::String,
    #[prost(bool, tag = "4")]
    pub requires_review: bool,
    #[prost(enumeration = "DesktopApprovalChoiceKind", tag = "5")]
    pub kind: i32,
    #[prost(enumeration = "DesktopApprovalScope", tag = "6")]
    pub scope: i32,
    /// 仅 START_PLAN：计划开始后的权限模式。
    #[prost(enumeration = "PermissionId", optional, tag = "7")]
    pub start_mode: ::core::option::Option<i32>,
    /// 主按钮；每个 pending 至多一个。
    #[prost(bool, tag = "8")]
    pub primary: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopPending {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(enumeration = "DesktopPendingKind", tag = "2")]
    pub kind: i32,
    #[prost(string, tag = "3")]
    pub summary: ::prost::alloc::string::String,
    /// 原生 Harness 的动态结构，JSON 文本；不是 Host 内部状态序列化。
    #[prost(string, optional, tag = "4")]
    pub detail_json: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(bool, tag = "5")]
    pub detail_truncated: bool,
    #[prost(string, optional, tag = "6")]
    pub detail_cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// 仅完整读取该版本后由 Host 发出，不得与 detail_truncated 同时出现。
    #[prost(string, optional, tag = "7")]
    pub review_token: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, repeated, tag = "8")]
    pub choices: ::prost::alloc::vec::Vec<DesktopApprovalChoice>,
    /// 问题类 pending 所问的问题，按 Agent 的顺序；用 DesktopRespondAnswers 回答。
    #[prost(message, repeated, tag = "9")]
    pub questions: ::prost::alloc::vec::Vec<PendingQuestion>,
    #[prost(string, optional, tag = "10")]
    pub unavailable_reason: ::core::option::Option<::prost::alloc::string::String>,
}
/// 游标绑定特定资源版本；版本不再可读时返回 stale_cursor，不拼接不同版本。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopToolOutputPage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "3")]
    pub tool_id: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub version: ::prost::alloc::string::String,
    #[prost(string, tag = "5")]
    pub text: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "6")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopPendingDetailPage {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(string, tag = "3")]
    pub pending_id: ::prost::alloc::string::String,
    #[prost(string, tag = "4")]
    pub version: ::prost::alloc::string::String,
    /// 原生 JSON 的连续 UTF-8 文本片段，拼完后才解析；单片不一定是合法 JSON。
    #[prost(string, tag = "5")]
    pub json_chunk: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "6")]
    pub next_cursor: ::core::option::Option<::prost::alloc::string::String>,
    /// 只有同一版本完整读取完后发出，与 next_cursor 互斥。
    #[prost(string, optional, tag = "7")]
    pub review_token: ::core::option::Option<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopImageData {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    /// 此次返回字节的元数据；必须 available，bytes 与 data 长度一致。
    #[prost(message, optional, tag = "3")]
    pub image: ::core::option::Option<ImageRef>,
    #[prost(bytes = "vec", tag = "4")]
    pub data: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopInFlightKind {
    Unspecified = 0,
    /// target：命令行。
    Running = 1,
    /// target：文件路径（以下三种同）。
    Editing = 2,
    Creating = 3,
    Reading = 4,
    /// target：搜索内容。
    Searching = 5,
    SearchingWeb = 6,
    /// target：网址。
    OpeningWeb = 7,
    /// 启动子代理；target 为空。
    LaunchingAgent = 8,
    /// 其他工具；target 为工具名。
    Calling = 9,
}
impl DesktopInFlightKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_IN_FLIGHT_KIND_UNSPECIFIED",
            Self::Running => "DESKTOP_IN_FLIGHT_KIND_RUNNING",
            Self::Editing => "DESKTOP_IN_FLIGHT_KIND_EDITING",
            Self::Creating => "DESKTOP_IN_FLIGHT_KIND_CREATING",
            Self::Reading => "DESKTOP_IN_FLIGHT_KIND_READING",
            Self::Searching => "DESKTOP_IN_FLIGHT_KIND_SEARCHING",
            Self::SearchingWeb => "DESKTOP_IN_FLIGHT_KIND_SEARCHING_WEB",
            Self::OpeningWeb => "DESKTOP_IN_FLIGHT_KIND_OPENING_WEB",
            Self::LaunchingAgent => "DESKTOP_IN_FLIGHT_KIND_LAUNCHING_AGENT",
            Self::Calling => "DESKTOP_IN_FLIGHT_KIND_CALLING",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_IN_FLIGHT_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_IN_FLIGHT_KIND_RUNNING" => Some(Self::Running),
            "DESKTOP_IN_FLIGHT_KIND_EDITING" => Some(Self::Editing),
            "DESKTOP_IN_FLIGHT_KIND_CREATING" => Some(Self::Creating),
            "DESKTOP_IN_FLIGHT_KIND_READING" => Some(Self::Reading),
            "DESKTOP_IN_FLIGHT_KIND_SEARCHING" => Some(Self::Searching),
            "DESKTOP_IN_FLIGHT_KIND_SEARCHING_WEB" => Some(Self::SearchingWeb),
            "DESKTOP_IN_FLIGHT_KIND_OPENING_WEB" => Some(Self::OpeningWeb),
            "DESKTOP_IN_FLIGHT_KIND_LAUNCHING_AGENT" => Some(Self::LaunchingAgent),
            "DESKTOP_IN_FLIGHT_KIND_CALLING" => Some(Self::Calling),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopToolState {
    Unspecified = 0,
    Running = 1,
    Completed = 2,
    Failed = 3,
    Cancelled = 4,
}
impl DesktopToolState {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_TOOL_STATE_UNSPECIFIED",
            Self::Running => "DESKTOP_TOOL_STATE_RUNNING",
            Self::Completed => "DESKTOP_TOOL_STATE_COMPLETED",
            Self::Failed => "DESKTOP_TOOL_STATE_FAILED",
            Self::Cancelled => "DESKTOP_TOOL_STATE_CANCELLED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_TOOL_STATE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_TOOL_STATE_RUNNING" => Some(Self::Running),
            "DESKTOP_TOOL_STATE_COMPLETED" => Some(Self::Completed),
            "DESKTOP_TOOL_STATE_FAILED" => Some(Self::Failed),
            "DESKTOP_TOOL_STATE_CANCELLED" => Some(Self::Cancelled),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopPendingKind {
    Unspecified = 0,
    Approval = 1,
    Question = 2,
    Plan = 3,
}
impl DesktopPendingKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_PENDING_KIND_UNSPECIFIED",
            Self::Approval => "DESKTOP_PENDING_KIND_APPROVAL",
            Self::Question => "DESKTOP_PENDING_KIND_QUESTION",
            Self::Plan => "DESKTOP_PENDING_KIND_PLAN",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_PENDING_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_PENDING_KIND_APPROVAL" => Some(Self::Approval),
            "DESKTOP_PENDING_KIND_QUESTION" => Some(Self::Question),
            "DESKTOP_PENDING_KIND_PLAN" => Some(Self::Plan),
            _ => None,
        }
    }
}
/// 选择是什么，客户端据此本地化标签；label 只是英文兜底。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopApprovalChoiceKind {
    Unspecified = 0,
    AllowOnce = 1,
    /// detail：Codex 授权的目录（可为空）或 Claude 的规则 JSON。
    AllowForSession = 2,
    /// 写入持久规则，范围见 scope；detail 为规则。
    AllowAlways = 3,
    Deny = 4,
    Cancel = 5,
    /// 记住网络拒绝规则（Codex）；detail 为规则。
    RememberDenial = 6,
    /// 按 start_mode 开始执行计划。
    StartPlan = 7,
    /// 继续规划；RespondChoice 可带 feedback（要改什么）。
    KeepPlanning = 8,
}
impl DesktopApprovalChoiceKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_APPROVAL_CHOICE_KIND_UNSPECIFIED",
            Self::AllowOnce => "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_ONCE",
            Self::AllowForSession => "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_FOR_SESSION",
            Self::AllowAlways => "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_ALWAYS",
            Self::Deny => "DESKTOP_APPROVAL_CHOICE_KIND_DENY",
            Self::Cancel => "DESKTOP_APPROVAL_CHOICE_KIND_CANCEL",
            Self::RememberDenial => "DESKTOP_APPROVAL_CHOICE_KIND_REMEMBER_DENIAL",
            Self::StartPlan => "DESKTOP_APPROVAL_CHOICE_KIND_START_PLAN",
            Self::KeepPlanning => "DESKTOP_APPROVAL_CHOICE_KIND_KEEP_PLANNING",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_APPROVAL_CHOICE_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_ONCE" => Some(Self::AllowOnce),
            "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_FOR_SESSION" => {
                Some(Self::AllowForSession)
            }
            "DESKTOP_APPROVAL_CHOICE_KIND_ALLOW_ALWAYS" => Some(Self::AllowAlways),
            "DESKTOP_APPROVAL_CHOICE_KIND_DENY" => Some(Self::Deny),
            "DESKTOP_APPROVAL_CHOICE_KIND_CANCEL" => Some(Self::Cancel),
            "DESKTOP_APPROVAL_CHOICE_KIND_REMEMBER_DENIAL" => Some(Self::RememberDenial),
            "DESKTOP_APPROVAL_CHOICE_KIND_START_PLAN" => Some(Self::StartPlan),
            "DESKTOP_APPROVAL_CHOICE_KIND_KEEP_PLANNING" => Some(Self::KeepPlanning),
            _ => None,
        }
    }
}
/// ALLOW_ALWAYS 的持久范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum DesktopApprovalScope {
    Unspecified = 0,
    /// Codex execpolicy 规则。
    Rule = 1,
    /// Codex 网络主机规则。
    NetworkHost = 2,
    /// Claude 的 localSettings / projectSettings / userSettings。
    LocalProject = 3,
    SharedProject = 4,
    User = 5,
}
impl DesktopApprovalScope {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "DESKTOP_APPROVAL_SCOPE_UNSPECIFIED",
            Self::Rule => "DESKTOP_APPROVAL_SCOPE_RULE",
            Self::NetworkHost => "DESKTOP_APPROVAL_SCOPE_NETWORK_HOST",
            Self::LocalProject => "DESKTOP_APPROVAL_SCOPE_LOCAL_PROJECT",
            Self::SharedProject => "DESKTOP_APPROVAL_SCOPE_SHARED_PROJECT",
            Self::User => "DESKTOP_APPROVAL_SCOPE_USER",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "DESKTOP_APPROVAL_SCOPE_UNSPECIFIED" => Some(Self::Unspecified),
            "DESKTOP_APPROVAL_SCOPE_RULE" => Some(Self::Rule),
            "DESKTOP_APPROVAL_SCOPE_NETWORK_HOST" => Some(Self::NetworkHost),
            "DESKTOP_APPROVAL_SCOPE_LOCAL_PROJECT" => Some(Self::LocalProject),
            "DESKTOP_APPROVAL_SCOPE_SHARED_PROJECT" => Some(Self::SharedProject),
            "DESKTOP_APPROVAL_SCOPE_USER" => Some(Self::User),
            _ => None,
        }
    }
}
/// Opaque authorization issued on the authenticated control stream. The Host stores
/// device, connection, resource, range and expiry; IDs alone convey no authority.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerResourceGrant {
    #[prost(bytes = "vec", tag = "1")]
    pub grant: ::prost::alloc::vec::Vec<u8>,
    #[prost(string, tag = "2")]
    pub transfer_id: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub resource_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "4")]
    pub offset: u64,
    #[prost(uint64, tag = "5")]
    pub length: u64,
    #[prost(uint64, tag = "6")]
    pub expires_unix_ms: u64,
    #[prost(string, tag = "7")]
    pub request_id: ::prost::alloc::string::String,
    #[prost(string, tag = "8")]
    pub epoch: ::prost::alloc::string::String,
    #[prost(enumeration = "PeerTransferDirection", tag = "9")]
    pub direction: i32,
    #[prost(bytes = "vec", tag = "10")]
    pub sha256: ::prost::alloc::vec::Vec<u8>,
    #[prost(uint64, tag = "11")]
    pub total_bytes: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PeerTransferDirection {
    Unspecified = 0,
    Upload = 1,
    Download = 2,
}
impl PeerTransferDirection {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PEER_TRANSFER_DIRECTION_UNSPECIFIED",
            Self::Upload => "PEER_TRANSFER_DIRECTION_UPLOAD",
            Self::Download => "PEER_TRANSFER_DIRECTION_DOWNLOAD",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PEER_TRANSFER_DIRECTION_UNSPECIFIED" => Some(Self::Unspecified),
            "PEER_TRANSFER_DIRECTION_UPLOAD" => Some(Self::Upload),
            "PEER_TRANSFER_DIRECTION_DOWNLOAD" => Some(Self::Download),
            _ => None,
        }
    }
}
/// Request accepted, not native completion or cancellation confirmation. No revision for
/// connection-local context. Config/queue/session writes normally return their typed state.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopOperationAcknowledged {
    #[prost(uint64, optional, tag = "1")]
    pub revision: ::core::option::Option<u64>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct DesktopReply {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(int64, optional, tag = "3")]
    pub host_now_ms: ::core::option::Option<i64>,
    #[prost(
        oneof = "desktop_reply::Result",
        tags = "10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 43, 44, 45, 46, 47, 48, 49, 50, 51"
    )]
    pub result: ::core::option::Option<desktop_reply::Result>,
}
/// Nested message and enum types in `DesktopReply`.
pub mod desktop_reply {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "10")]
        Failure(super::Failure),
        #[prost(message, tag = "11")]
        Acknowledged(super::DesktopOperationAcknowledged),
        #[prost(message, tag = "12")]
        Snapshot(super::DesktopSnapshot),
        #[prost(message, tag = "13")]
        Settings(super::HostSettingsSnapshot),
        #[prost(message, tag = "14")]
        SettingsUpdate(super::SettingsUpdateResult),
        #[prost(message, tag = "15")]
        Conversation(super::DesktopConversation),
        #[prost(message, tag = "16")]
        ToolOutput(super::DesktopToolOutputPage),
        #[prost(message, tag = "17")]
        PendingDetail(super::DesktopPendingDetailPage),
        #[prost(message, tag = "18")]
        Image(super::DesktopImageData),
        #[prost(message, tag = "19")]
        Queue(super::DesktopQueuePage),
        #[prost(message, tag = "20")]
        SessionConfiguration(super::DesktopSessionConfiguration),
        #[prost(message, tag = "21")]
        Models(super::DesktopModelOptions),
        #[prost(message, tag = "22")]
        Worktrees(super::DesktopWorktreePage),
        #[prost(message, tag = "23")]
        SessionWorktree(super::DesktopSessionWorktree),
        #[prost(message, tag = "24")]
        WorktreeJob(super::DesktopWorktreeJob),
        #[prost(message, tag = "25")]
        Projects(super::DesktopProjectPage),
        #[prost(message, tag = "26")]
        ProjectImport(super::DesktopProjectImportJob),
        #[prost(message, tag = "27")]
        Runtimes(super::DesktopRuntimeSnapshot),
        #[prost(message, tag = "28")]
        RuntimeJob(super::DesktopRuntimeDetectionJob),
        #[prost(message, tag = "29")]
        Integrations(super::DesktopIntegrationSnapshot),
        #[prost(message, tag = "30")]
        IntegrationJob(super::DesktopIntegrationJob),
        #[prost(message, tag = "31")]
        SessionOpened(super::DesktopSessionOpened),
        #[prost(message, tag = "32")]
        Marks(super::DesktopSessionMarks),
        #[prost(message, tag = "33")]
        Input(super::DesktopInputRecord),
        #[prost(message, tag = "34")]
        FilePreview(super::DesktopFilePreview),
        #[prost(message, tag = "35")]
        DeferredFork(super::DesktopDeferredForkIntent),
        #[prost(message, tag = "36")]
        History(super::DesktopHistoryStatus),
        #[prost(message, tag = "37")]
        HistoryJob(super::DesktopHistoryRefreshJob),
        #[prost(message, tag = "38")]
        Attention(super::DesktopAttentionPage),
        #[prost(message, tag = "39")]
        Subscription(super::DesktopSubscriptionReady),
        #[prost(message, tag = "40")]
        Remote(super::DesktopRemoteStatus),
        #[prost(message, tag = "41")]
        Devices(super::DesktopDevicePage),
        #[prost(message, tag = "43")]
        Pairing(super::DesktopPairingSnapshot),
        #[prost(message, tag = "44")]
        AttachmentCapabilities(super::AttachmentCapabilities),
        #[prost(message, tag = "45")]
        AttachmentUpload(super::DesktopAttachmentUploadResult),
        #[prost(message, tag = "46")]
        MaintenanceLease(super::DesktopMaintenanceLease),
        #[prost(message, tag = "47")]
        AutoStart(super::DesktopAutoStart),
        #[prost(message, tag = "48")]
        AccountUsage(super::DesktopAccountUsage),
        #[prost(message, tag = "49")]
        ResourcePrepared(super::DesktopResourcePrepared),
        #[prost(message, tag = "50")]
        Workspace(super::DesktopWorkspaceReply),
        #[prost(message, tag = "51")]
        HostMetrics(super::DesktopHostMetrics),
    }
}
/// Granted to the owner connection that asked; bound to identity.epoch and generation. The
/// token is a secret: replies carry it only to that connection and nothing logs it.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopMaintenanceLease {
    #[prost(message, optional, tag = "1")]
    pub identity: ::core::option::Option<HostIdentity>,
    #[prost(string, tag = "2")]
    pub token: ::prost::alloc::string::String,
    #[prost(uint64, tag = "3")]
    pub generation: u64,
    /// Lifetime from the grant; the caller must commit well before it ends.
    #[prost(uint32, tag = "4")]
    pub expires_in_ms: u32,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct DesktopResourcePrepared {
    #[prost(message, optional, tag = "1")]
    pub grant: ::core::option::Option<PeerResourceGrant>,
    #[prost(message, optional, tag = "2")]
    pub session: ::core::option::Option<SessionAddress>,
    #[prost(message, optional, tag = "3")]
    pub image: ::core::option::Option<ImageRef>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Frame {
    #[prost(enumeration = "Compression", tag = "1")]
    pub compression: i32,
    #[prost(bytes = "vec", tag = "2")]
    pub body: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct ClientMessage {
    #[prost(oneof = "client_message::Kind", tags = "4, 5, 6, 7")]
    pub kind: ::core::option::Option<client_message::Kind>,
}
/// Nested message and enum types in `ClientMessage`.
pub mod client_message {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "4")]
        Request(super::Request),
        #[prost(message, tag = "5")]
        UpdatesUnsubscribe(super::UpdatesUnsubscribe),
        #[prost(message, tag = "6")]
        ServiceHello(super::ServiceHello),
        #[prost(message, tag = "7")]
        DesktopRequest(super::DesktopRequest),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostMessage {
    #[prost(oneof = "host_message::Kind", tags = "4, 5, 6, 7, 8, 9, 10, 11")]
    pub kind: ::core::option::Option<host_message::Kind>,
}
/// Nested message and enum types in `HostMessage`.
pub mod host_message {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "4")]
        Reply(super::Reply),
        #[prost(message, tag = "5")]
        Updates(super::Updates),
        #[prost(message, tag = "6")]
        Error(super::ConnectionError),
        #[prost(message, tag = "7")]
        Bye(super::Bye),
        #[prost(message, tag = "8")]
        ServiceWelcome(super::ServiceWelcome),
        #[prost(message, tag = "9")]
        DesktopReply(super::DesktopReply),
        #[prost(message, tag = "10")]
        ResourceChanges(super::DesktopResourceChanges),
        #[prost(message, tag = "11")]
        SubscriptionInvalidated(super::DesktopSubscriptionInvalidated),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ConnectionError {
    #[prost(string, tag = "1")]
    pub code: ::prost::alloc::string::String,
    /// 仅 code 为 revision_mismatch 时填：让客户端知道 Host 说哪个协议 revision、是哪个版本。
    #[prost(message, optional, tag = "2")]
    pub identity: ::core::option::Option<HostIdentity>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Bye {
    #[prost(string, tag = "1")]
    pub reason: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct Updates {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct UpdatesUnsubscribe {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Request {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(oneof = "request::Kind", tags = "10, 12, 20, 30")]
    pub kind: ::core::option::Option<request::Kind>,
}
/// Nested message and enum types in `Request`.
pub mod request {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Kind {
        #[prost(message, tag = "10")]
        UpdatesSubscribe(super::UpdatesSubscribe),
        #[prost(message, tag = "12")]
        Attention(super::AttentionRequest),
        #[prost(message, tag = "20")]
        Catalog(super::CatalogRequest),
        #[prost(message, tag = "30")]
        Control(super::ControlRequest),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct Reply {
    #[prost(string, tag = "1")]
    pub id: ::prost::alloc::string::String,
    #[prost(int64, tag = "2")]
    pub host_now_ms: i64,
    #[prost(oneof = "reply::Result", tags = "10, 11, 13, 20, 30")]
    pub result: ::core::option::Option<reply::Result>,
}
/// Nested message and enum types in `Reply`.
pub mod reply {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Result {
        #[prost(string, tag = "10")]
        Error(::prost::alloc::string::String),
        #[prost(message, tag = "11")]
        UpdatesSubscribe(super::SubscribeResult),
        #[prost(message, tag = "13")]
        Attention(super::DesktopAttentionPage),
        #[prost(message, tag = "20")]
        Catalog(super::CatalogReply),
        #[prost(message, tag = "30")]
        Control(super::ControlReply),
    }
}
/// 订阅的范围：整个目录，或一个会话（须是目录中已有的）。
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct UpdatesSubscribe {
    #[prost(oneof = "updates_subscribe::Scope", tags = "1, 2")]
    pub scope: ::core::option::Option<updates_subscribe::Scope>,
}
/// Nested message and enum types in `UpdatesSubscribe`.
pub mod updates_subscribe {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Scope {
        #[prost(message, tag = "1")]
        Catalog(super::CatalogScope),
        #[prost(message, tag = "2")]
        Conversation(super::ConversationScope),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct CatalogScope {
    #[prost(message, optional, tag = "1")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct ConversationScope {
    #[prost(enumeration = "Provider", tag = "1")]
    pub provider: i32,
    /// 会话的 opaque ID，客户端原样保存。
    #[prost(string, tag = "2")]
    pub session_id: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "3")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct SubscribeResult {
    #[prost(uint32, tag = "1")]
    pub updates_version: u32,
}
/// Latest attention snapshot, newest first. Read-only; changes invalidate catalog subscribers.
/// Foreground clients baseline this snapshot and surface only new notice IDs.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct AttentionRequest {
    #[prost(message, optional, tag = "1")]
    pub source_filter: ::core::option::Option<SessionSourceFilter>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum Compression {
    None = 0,
    Deflate = 1,
}
impl Compression {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::None => "COMPRESSION_NONE",
            Self::Deflate => "COMPRESSION_DEFLATE",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "COMPRESSION_NONE" => Some(Self::None),
            "COMPRESSION_DEFLATE" => Some(Self::Deflate),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerCapabilities {
    #[prost(uint32, tag = "1")]
    pub max_frame_bytes: u32,
    #[prost(uint32, tag = "2")]
    pub max_bulk_streams: u32,
}
/// First message on the unique client-initiated control stream; <= 64 KiB.
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerHello {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(message, optional, tag = "2")]
    pub capabilities: ::core::option::Option<PeerCapabilities>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerChallenge {
    #[prost(bytes = "vec", tag = "1")]
    pub nonce: ::prost::alloc::vec::Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub connection_id: ::prost::alloc::vec::Vec<u8>,
    #[prost(message, optional, tag = "3")]
    pub binding: ::core::option::Option<PeerIdentityBinding>,
    #[prost(message, optional, tag = "4")]
    pub capabilities: ::core::option::Option<PeerCapabilities>,
    #[prost(uint32, tag = "5")]
    pub version: u32,
}
/// P-256 signature over canonical transcript; never raw protobuf serialization.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAuthenticate {
    #[prost(string, tag = "1")]
    pub device_id: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "2")]
    pub signature: ::prost::alloc::vec::Vec<u8>,
}
/// Invitation is a one-time secret, not relay admission or a permanent credential.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerPair {
    #[prost(bytes = "vec", tag = "1")]
    pub invitation: ::prost::alloc::vec::Vec<u8>,
    #[prost(bytes = "vec", tag = "2")]
    pub device_public_key: ::prost::alloc::vec::Vec<u8>,
    #[prost(string, tag = "3")]
    pub device_name: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "4")]
    pub signature: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAuthenticated {
    #[prost(string, tag = "1")]
    pub device_id: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "2")]
    pub connection_id: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerStreamPreface {
    #[prost(uint32, tag = "1")]
    pub version: u32,
    #[prost(enumeration = "PeerStreamKind", tag = "2")]
    pub kind: i32,
    #[prost(string, tag = "3")]
    pub transfer_id: ::prost::alloc::string::String,
    #[prost(bytes = "vec", tag = "4")]
    pub grant: ::prost::alloc::vec::Vec<u8>,
    #[prost(string, tag = "5")]
    pub resource_id: ::prost::alloc::string::String,
    #[prost(uint64, tag = "6")]
    pub offset: u64,
    #[prost(uint64, tag = "7")]
    pub length: u64,
    #[prost(enumeration = "PeerTransferDirection", tag = "8")]
    pub direction: i32,
    #[prost(string, tag = "9")]
    pub epoch: ::prost::alloc::string::String,
    /// Loopback port on the Host (1..=65535) when kind is PEER_STREAM_KIND_PORT_FORWARD.
    #[prost(uint32, tag = "10")]
    pub target_port: u32,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerError {
    #[prost(enumeration = "PeerErrorCode", tag = "1")]
    pub code: i32,
}
/// The length-prefixed control payload is always this envelope. Reject missing or
/// out-of-phase bodies; never guess a message type by attempting protobuf decodes.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerControl {
    #[prost(oneof = "peer_control::Body", tags = "1, 2, 3, 4, 5, 6, 7, 8")]
    pub body: ::core::option::Option<peer_control::Body>,
}
/// Nested message and enum types in `PeerControl`.
pub mod peer_control {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "1")]
        Hello(super::PeerHello),
        #[prost(message, tag = "2")]
        Challenge(super::PeerChallenge),
        #[prost(message, tag = "3")]
        Authenticate(super::PeerAuthenticate),
        #[prost(message, tag = "4")]
        Pair(super::PeerPair),
        #[prost(message, tag = "5")]
        Authenticated(super::PeerAuthenticated),
        #[prost(message, tag = "6")]
        Grant(super::PeerResourceGrant),
        #[prost(message, tag = "7")]
        Error(super::PeerError),
        #[prost(message, tag = "8")]
        Frame(super::Frame),
    }
}
/// At most 64 KiB of data and 1 KiB envelope; terminal result is Host-authored.
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAttachmentFrame {
    #[prost(oneof = "peer_attachment_frame::Body", tags = "1, 2, 3, 4")]
    pub body: ::core::option::Option<peer_attachment_frame::Body>,
}
/// Nested message and enum types in `PeerAttachmentFrame`.
pub mod peer_attachment_frame {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Body {
        #[prost(message, tag = "1")]
        Chunk(super::PeerAttachmentChunk),
        #[prost(message, tag = "2")]
        Ack(super::PeerAttachmentAck),
        #[prost(message, tag = "3")]
        Result(super::PeerAttachmentResult),
        #[prost(message, tag = "4")]
        Error(super::PeerAttachmentError),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAttachmentChunk {
    #[prost(uint64, tag = "1")]
    pub offset: u64,
    #[prost(bytes = "vec", tag = "2")]
    pub data: ::prost::alloc::vec::Vec<u8>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAttachmentAck {
    #[prost(uint64, tag = "1")]
    pub next_offset: u64,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAttachmentResult {
    #[prost(uint64, tag = "1")]
    pub total_bytes: u64,
    #[prost(bytes = "vec", tag = "2")]
    pub sha256: ::prost::alloc::vec::Vec<u8>,
    #[prost(message, optional, tag = "3")]
    pub upload: ::core::option::Option<DesktopAttachmentUploadResult>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct PeerAttachmentError {
    #[prost(string, tag = "1")]
    pub code: ::prost::alloc::string::String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PeerStreamKind {
    Unspecified = 0,
    Control = 1,
    Attachment = 2,
    PortForward = 3,
}
impl PeerStreamKind {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PEER_STREAM_KIND_UNSPECIFIED",
            Self::Control => "PEER_STREAM_KIND_CONTROL",
            Self::Attachment => "PEER_STREAM_KIND_ATTACHMENT",
            Self::PortForward => "PEER_STREAM_KIND_PORT_FORWARD",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PEER_STREAM_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "PEER_STREAM_KIND_CONTROL" => Some(Self::Control),
            "PEER_STREAM_KIND_ATTACHMENT" => Some(Self::Attachment),
            "PEER_STREAM_KIND_PORT_FORWARD" => Some(Self::PortForward),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum PeerErrorCode {
    Unspecified = 0,
    Incompatible = 1,
    Unauthenticated = 2,
    Forbidden = 3,
    ResourceLimit = 4,
    Malformed = 5,
}
impl PeerErrorCode {
    /// String value of the enum field names used in the ProtoBuf definition.
    ///
    /// The values are not transformed in any way and thus are considered stable
    /// (if the ProtoBuf definition does not change) and safe for programmatic use.
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "PEER_ERROR_CODE_UNSPECIFIED",
            Self::Incompatible => "PEER_ERROR_CODE_INCOMPATIBLE",
            Self::Unauthenticated => "PEER_ERROR_CODE_UNAUTHENTICATED",
            Self::Forbidden => "PEER_ERROR_CODE_FORBIDDEN",
            Self::ResourceLimit => "PEER_ERROR_CODE_RESOURCE_LIMIT",
            Self::Malformed => "PEER_ERROR_CODE_MALFORMED",
        }
    }
    /// Creates an enum from field names used in the ProtoBuf definition.
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "PEER_ERROR_CODE_UNSPECIFIED" => Some(Self::Unspecified),
            "PEER_ERROR_CODE_INCOMPATIBLE" => Some(Self::Incompatible),
            "PEER_ERROR_CODE_UNAUTHENTICATED" => Some(Self::Unauthenticated),
            "PEER_ERROR_CODE_FORBIDDEN" => Some(Self::Forbidden),
            "PEER_ERROR_CODE_RESOURCE_LIMIT" => Some(Self::ResourceLimit),
            "PEER_ERROR_CODE_MALFORMED" => Some(Self::Malformed),
            _ => None,
        }
    }
}
