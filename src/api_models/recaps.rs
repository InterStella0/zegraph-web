use chrono::{DateTime, Utc};
use poem_openapi::Object;
use serde::{Deserialize, Serialize};
use crate::core::utils::AnonRow;

/// A server that has a recap.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapServer {
    pub server_id: String,
    pub server_name: String,
    pub community_name: Option<String>,
    pub readable_link: Option<String>,
}

/// A map's year on one server.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapMap {
    pub map: String,
    /// Hours the map was running. Inside a region window, only the hours within that window.
    pub hours: f64,
    /// Everyone's time on the map added up.
    pub player_hours: f64,
    /// Number of times the map was played.
    pub sessions: i64,
    /// Empty when unknown.
    pub creators: Vec<String>,
}

/// The most played maps within one daily time window.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapRegion {
    pub name: String,
    /// `HH:MM`, UTC.
    pub start_utc: String,
    /// `HH:MM`, UTC.
    pub end_utc: String,
    pub maps: Vec<RecapMap>,
}

/// Player hours across all of a creator's maps. Co-creators are each credited in full.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapCreator {
    pub name: String,
    pub maps: i64,
    pub player_hours: f64,
    pub top_map: String,
    pub top_map_player_hours: f64,
}

/// A ranked player.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapPlayer {
    pub id: String,
    pub name: String,
    pub hours: f64,
    /// This row is masked for the viewer.
    #[serde(default)]
    pub is_anonymous: bool,
    /// The public sees this row as Anonymous, whether or not the viewer does.
    #[serde(default)]
    pub hidden_from_others: bool,
}

/// A player first seen on the server in the recap's year.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapNewcomer {
    pub id: String,
    pub name: String,
    pub hours: f64,
    pub first_seen: DateTime<Utc>,
    /// Hours on casual-only maps.
    pub casual_hours: f64,
    /// Hours on tryhard-only maps.
    pub tryhard_hours: f64,
    /// Hours on maps marked both casual and tryhard.
    pub mixed_hours: f64,
    #[serde(default)]
    pub is_anonymous: bool,
    #[serde(default)]
    pub hidden_from_others: bool,
}

/// The player with the most hours on a map.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapChampion {
    pub id: String,
    pub name: String,
    pub hours: f64,
    pub map: String,
    #[serde(default)]
    pub is_anonymous: bool,
    #[serde(default)]
    pub hidden_from_others: bool,
}

#[derive(Object, Serialize, Deserialize, Clone)]
pub struct RecapTotals {
    pub player_hours: f64,
    pub map_sessions: i64,
    pub map_hours: f64,
    pub unique_players: i64,
    pub unique_maps: i64,
    /// Share (0 to 1) of map hours on maps nobody has marked as having lasers or not.
    pub unflagged_laser_share: f64,
}

/// All empty when over a third of the map hours are on maps tagged neither casual nor tryhard.
#[derive(Object, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct RecapMapTypes {
    pub casual: Vec<RecapMap>,
    pub tryhard: Vec<RecapMap>,
    /// Maps marked both casual and tryhard.
    pub mixed: Vec<RecapMap>,
    pub laser: Vec<RecapMap>,
}

#[derive(Object, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct RecapPlayers {
    pub top: Vec<RecapPlayer>,
    pub casual: Vec<RecapPlayer>,
    pub tryhard: Vec<RecapPlayer>,
    /// Empty when the server itself was first tracked that year.
    pub newcomers: Vec<RecapNewcomer>,
    /// Most hours on the most played map.
    pub devoted: Vec<RecapPlayer>,
    /// The top player of each of the ten most played maps.
    pub champions: Vec<RecapChampion>,
}

impl RecapPlayers {
    pub fn rows_mut(&mut self) -> Vec<&mut (dyn AnonRow + Send)> {
        fn rows<T: AnonRow + Send>(list: &mut [T]) -> impl Iterator<Item = &mut (dyn AnonRow + Send)> {
            list.iter_mut().map(|row| row as &mut (dyn AnonRow + Send))
        }
        rows(&mut self.top)
            .chain(rows(&mut self.casual))
            .chain(rows(&mut self.tryhard))
            .chain(rows(&mut self.newcomers))
            .chain(rows(&mut self.devoted))
            .chain(rows(&mut self.champions))
            .collect()
    }
}

/// One server's year. Every list holds at most ten rows, best first.
#[derive(Object, Serialize, Deserialize, Clone)]
pub struct ServerRecap {
    pub year: i32,
    pub server_id: String,
    pub server_name: String,
    pub community_name: Option<String>,
    pub game: Option<String>,
    pub generated_at: DateTime<Utc>,
    /// First tracked player session of the year.
    pub tracked_from: DateTime<Utc>,
    /// Last tracked player session of the year.
    pub tracked_until: DateTime<Utc>,
    pub totals: RecapTotals,
    pub most_played: Vec<RecapMap>,
    pub most_player_hours: Vec<RecapMap>,
    pub most_sessions: Vec<RecapMap>,
    pub by_type: RecapMapTypes,
    pub by_region: Vec<RecapRegion>,
    pub creators: Vec<RecapCreator>,
    pub players: RecapPlayers,
}
