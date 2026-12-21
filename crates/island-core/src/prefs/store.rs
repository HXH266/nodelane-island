//! 商店只向窗口发布展示快照；签名、包文件和下载凭据不进入 UI。
use crate::view::DecodedImage;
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

#[derive(Clone, Default)]
pub struct Screenshot {
    pub alt: String,
    pub image: Option<Arc<DecodedImage>>,
    pub failed: bool,
}

#[derive(Clone, Default)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub icon: Option<String>,
    pub image: Option<Arc<DecodedImage>>,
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
    pub screenshots: Vec<Screenshot>,
    pub readme: Option<String>,
    /// 安装时回传，避免用户看到的包被后到的刷新结果替换。
    pub ticket: String,
}

pub const DEFAULT_AUTO_UPDATE: bool = true;

#[derive(Clone)]
pub struct Catalog {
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
    pub managed: BTreeSet<String>,
    pub detail: Option<Item>,
    /// 更新成功后候选会离开列表，仍须能用提交时的票据确认结果。
    pub last_install: Option<(String, Result<(), String>)>,
    pub more: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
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
            managed: BTreeSet::new(),
            detail: None,
            last_install: None,
            more: false,
            busy: false,
            error: None,
        }
    }
}

#[derive(Clone)]
pub enum Action {
    /// 搜索词与提交时的来源一起传递，避免排队期间单源筛选失效后扩大查询范围。
    Discover(String, Option<String>),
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
    Visible(Vec<String>),
    Detail(String),
    Choose {
        id: String,
        url: String,
    },
    Screenshot(usize),
    CloseDetail,
    Import(PathBuf),
    Install(String),
    Uninstall(String),
    /// 只确认本次列表中的更新票据，服务端逐项复核。
    UpdateAll(Vec<String>),
    AutoUpdate(bool),
    /// 仅确认当前发现结果中的新装票据，不能用于更新或选源。
    InstallSelected(Vec<String>),
}

impl Action {
    /// 视口、截图和释放详情不占用商店的交互请求槽。
    pub fn quiet(&self) -> bool {
        matches!(
            self,
            Self::Visible(_) | Self::Screenshot(_) | Self::CloseDetail
        )
    }
}
