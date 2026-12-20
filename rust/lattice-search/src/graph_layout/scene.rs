use super::Position3;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct SpatialScene {
    pub snapshot_id: String,
    pub layout_version: u32,
    pub graph_revision: String,
    pub truncated: bool,
    pub nodes: Vec<SpatialNode>,
    pub edges: Vec<SpatialEdge>,
    pub community_hulls: Vec<SpatialHull>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct SpatialNode {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub position3d: Position3,
    pub community_id: Option<String>,
    pub community_index: Option<u32>,
    pub superseded: bool,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct SpatialEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub superseded: bool,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct SpatialHull {
    pub community_id: String,
    pub community_index: u32,
    pub center: Position3,
    pub radius: f64,
}
