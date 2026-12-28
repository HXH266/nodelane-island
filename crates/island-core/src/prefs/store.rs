//! 商店只向窗口发布展示快照；签名、包文件和下载凭据不进入 UI。
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    pub name: String,
    pub url: String,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Install,
    Update,
    Installed,
    Conflict,
    Incompatible,
    Busy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Recent,
    Relevance,
    Downloads,
    Name,
}

#[derive(Clone)]
pub struct HistoryEntry {
    pub version: String,
    pub published: Option<String>,
    /// 旧版本可能从未填写说明，与下载或验签失败分开显示。
    pub notes: Result<Option<String>, ()>,
}

/// 宿主只交付已验签的展示资源；离线候选没有 URL，本地导入只携带包内图标。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StoreImage {
    pub url: Option<String>,
    pub size: u64,
    pub sha256: String,
    pub local: Option<Box<[u8]>>,
}

impl StoreImage {
    // 打包与展示共用同一上限；16 位 RGBA 解码每像素最多 8 字节。
    pub const MAX_PIXELS: u64 = 16 * 1024 * 1024;
    pub const MAX_ALLOC: u64 = 8 * Self::MAX_PIXELS;
    pub const MAX_SCREENSHOT: u64 = 8 * 1024 * 1024;

    pub fn fits(width: u32, height: u32) -> bool {
        (1..=Self::MAX_PIXELS).contains(&(u64::from(width) * u64::from(height)))
    }
}

impl std::hash::Hash for StoreImage {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // GPUI 每次查资产都会计算键，已知摘要时不再遍历本地图标。
        (&self.url, self.size, &self.sha256, self.local.is_some()).hash(state);
    }
}

#[derive(Clone, Default)]
pub struct Screenshot {
    pub alt: String,
    pub image: Arc<StoreImage>,
}

#[derive(Clone, Default)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub image: Option<Arc<StoreImage>>,
    pub version: String,
    pub installed: Option<String>,
    pub tags: Vec<String>,
    pub license: Option<String>,
    pub repository: Option<String>,
    pub downloads: Option<u64>,
    /// 所选源、所选版本的发布时间；保留时间戳，离线浏览时也按当前时间换算。
    pub published: Option<String>,
    /// 所选发行清单中的插件 ZIP 字节数，不含商店资料和外层封装。
    pub size: u64,
    /// 同版冲突时从 sources 中挑选，source 为当前选中源的显示名。
    pub source: String,
    pub sources: Vec<Source>,
    /// 仅同版冲突选定后携带，显示名称可能重名。
    pub selected_url: Option<String>,
    pub status: Status,
    pub error: Option<String>,
    /// 发现列表只带首张，详情带全部；本地导入不提供外部截图。
    pub screenshots: Vec<Screenshot>,
    pub readme: Option<String>,
    /// 只在详情中传递，关闭后释放已读取的历史。
    pub release_notes: Option<String>,
    pub history: Vec<HistoryEntry>,
    pub more_history: bool,
    /// 安装时回传，避免用户看到的包被后到的刷新结果替换。
    pub ticket: String,
}

pub const DEFAULT_AUTO_UPDATE: bool = true;
pub const DEFAULT_SHOW_SCREENSHOTS: bool = true;

#[derive(Clone)]
pub struct Catalog {
    pub cache: Arc<PathBuf>,
    pub sources: Vec<Source>,
    /// 连接失败或更新检查失败，以规范化地址关联，源名可重复或修改。
    pub source_errors: BTreeMap<String, String>,
    pub search_errors: Vec<String>,
    /// 个别插件查询失败时，源内其他插件仍可用。
    pub check_errors: Vec<String>,
    pub filter: Option<String>,
    /// 单源查询返回的 totalHits，尚未去重或筛选分类。多源不能直接相加。
    pub total_hits: Option<usize>,
    pub items: Vec<Item>,
    pub updates: Vec<Item>,
    /// 侧栏按全部启用源计数，列表和批量操作仍遵循当前筛选。
    pub update_count: usize,
    pub auto_update: bool,
    pub auto_update_excluded: BTreeSet<String>,
    pub show_screenshots: bool,
    pub managed: BTreeSet<String>,
    pub detail: Option<Item>,
    /// 多包导入预览，与详情互斥；本地路径只留在宿主。
    pub imports: Vec<Item>,
    /// 按插件 ID 占用安装位，换筛选、换票据或重新开窗仍能识别同一插件。
    pub installing: BTreeMap<String, String>,
    /// 消息可能合并，按原票据分别确认已离开列表的结果。
    pub install_results: BTreeMap<String, Result<(), String>>,
    pub more: bool,
    /// 更新检查期间仍可搜索和翻页。下载不占用检查或交互请求。
    pub checking: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            cache: Arc::default(),
            sources: vec![],
            source_errors: BTreeMap::new(),
            search_errors: vec![],
            check_errors: vec![],
            filter: None,
            total_hits: None,
            items: vec![],
            updates: vec![],
            update_count: 0,
            auto_update: DEFAULT_AUTO_UPDATE,
            auto_update_excluded: BTreeSet::new(),
            show_screenshots: DEFAULT_SHOW_SCREENSHOTS,
            managed: BTreeSet::new(),
            detail: None,
            imports: vec![],
            installing: BTreeMap::new(),
            install_results: BTreeMap::new(),
            more: false,
            checking: false,
            busy: false,
            error: None,
        }
    }
}

#[derive(Clone)]
pub enum Action {
    /// 搜索词与提交时的来源一起传递，避免排队期间单源筛选失效后扩大查询范围。
    Discover(String, Option<String>, Sort),
    More,
    Refresh,
    RefreshAll,
    Filter(Option<String>),
    SaveSource {
        previous: Option<String>,
        source: Source,
    },
    EnableSource(String, bool),
    RemoveSource(String),
    Detail(String),
    History(String),
    Choose {
        id: String,
        url: String,
    },
    CloseDetail,
    Import(Vec<PathBuf>),
    Install(String),
    Uninstall {
        id: String,
        clear_storage: bool,
    },
    UninstallSelected(BTreeSet<String>, bool),
    /// 只确认本次列表中的更新票据，服务端逐项复核。
    UpdateAll(Vec<String>),
    AutoUpdate(bool),
    /// 仅确认当前发现结果中的新装票据，不能用于更新或选源。
    InstallSelected(Vec<String>),
    /// 仅确认本次多包导入预览中的本地新装和更新。
    InstallLocal(Vec<String>),
    ShowScreenshots(bool),
    /// 允许自动更新时移除该 ID 的例外，仍遵循总开关。
    PluginAutoUpdate(String, bool),
}

impl Action {
    pub fn install_tickets(&self) -> &[String] {
        match self {
            Self::Install(ticket) => std::slice::from_ref(ticket),
            Self::InstallSelected(tickets)
            | Self::InstallLocal(tickets)
            | Self::UpdateAll(tickets) => tickets,
            _ => &[],
        }
    }

    /// 释放详情不占用商店的交互请求槽。
    pub fn quiet(&self) -> bool {
        matches!(self, Self::CloseDetail)
    }
}
