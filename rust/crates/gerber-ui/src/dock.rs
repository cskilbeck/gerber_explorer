use std::path::{Path, PathBuf};

use craft_behavior::Axis;
use craft_behavior::dock::{
    Column, DockEdge, Group, Layout, Node, Permissions, SplitSize, Workspace as DockWorkspace,
};
use craft_ui::contract::SizeLimits;
use craft_ui::docking::{PanelSpec, PanelSpecs};
use craft_window::policy::WindowKind;
use serde::{Deserialize, Serialize};

use crate::i18n::I18n;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, craft_ui::contract::MemoProps,
)]
pub enum GerberPanelId {
    Layers,
    Viewport,
    Info,
}

impl GerberPanelId {
    pub fn permissions(self) -> Permissions {
        match self {
            Self::Viewport => Permissions::ALL.movable(false).floatable(false).closable(false),
            Self::Layers | Self::Info => Permissions::ALL.closable(false),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, craft_ui::contract::PlainData)]
pub struct GerberPanelSpecs {
    pub layers_title: String,
    pub info_title: String,
}

impl GerberPanelSpecs {
    pub fn from_i18n(i18n: &I18n) -> Self {
        Self {
            layers_title: i18n.tr("panel.layers").to_string(),
            info_title: i18n.tr("panel.info").to_string(),
        }
    }
}

impl PanelSpecs<GerberPanelId> for GerberPanelSpecs {
    fn spec(&self, panel: &GerberPanelId) -> PanelSpec {
        match panel {
            GerberPanelId::Layers => {
                PanelSpec::new(self.layers_title.clone()).limits(SizeLimits::default())
            }
            GerberPanelId::Info => {
                PanelSpec::new(self.info_title.clone()).limits(SizeLimits::default())
            }
            GerberPanelId::Viewport => PanelSpec::new("Viewport")
                .limits(SizeLimits::default())
                .window_kind(WindowKind::Document)
                .hide_lone_tab(true),
        }
    }

    fn permissions(&self, panel: &GerberPanelId) -> Permissions {
        panel.permissions()
    }
}

const BESIDE_DOCK: SplitSize = SplitSize::Ratio(0.5);
const SIDE_COLUMN_WIDTH: f32 = 260.0;

pub fn default_dock_layout() -> DockWorkspace<GerberPanelId> {
    let left = Column::new(vec![Group::new(vec![GerberPanelId::Layers], 0)])
        .with_width(SIDE_COLUMN_WIDTH);
    let right = Column::new(vec![Group::new(vec![GerberPanelId::Info], 0)])
        .with_width(SIDE_COLUMN_WIDTH);
    let center_and_right = Node::split(
        Axis::X,
        BESIDE_DOCK,
        Node::tabs(vec![GerberPanelId::Viewport], 0),
        Node::dock(DockEdge::End, vec![right]),
    );
    let root = Node::split(
        Axis::X,
        BESIDE_DOCK,
        Node::dock(DockEdge::Start, vec![left]),
        center_and_right,
    );
    DockWorkspace::new(Layout::new(Some(root), Vec::new()))
}

pub fn layout_path_for_settings(settings_path: &Path) -> PathBuf {
    settings_path
        .parent()
        .map(|p| p.join("layout.json"))
        .unwrap_or_else(|| PathBuf::from("layout.json"))
}

pub fn load_dock_layout(path: &Path) -> DockWorkspace<GerberPanelId> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return default_dock_layout();
    };
    let Ok(mut saved) = serde_json::from_str::<DockWorkspace<GerberPanelId>>(&text) else {
        return default_dock_layout();
    };
    saved.reconcile(|_| true, |p| p.permissions(), &default_dock_layout());
    saved
}

pub fn save_dock_layout(path: &Path, layout: &DockWorkspace<GerberPanelId>) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(layout)
        && let Err(err) = std::fs::write(path, json)
    {
        log::warn!("Failed to save dock layout to {:?}: {err}", path);
    }
}
