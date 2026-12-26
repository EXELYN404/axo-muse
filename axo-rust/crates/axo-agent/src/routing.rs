//! The four FreeLLMAPI routing strategies.

use crate::db::RouteRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Balanced,
    Smartest,
    Fastest,
    Reliable,
}

impl Strategy {
    pub fn parse(value: &str) -> Self {
        match value {
            "smartest" => Self::Smartest,
            "fastest" => Self::Fastest,
            "reliable" => Self::Reliable,
            _ => Self::Balanced,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Balanced => "balanced",
            Self::Smartest => "smartest",
            Self::Fastest => "fastest",
            Self::Reliable => "reliable",
        }
    }

    pub fn all() -> [&'static str; 4] {
        ["balanced", "smartest", "fastest", "reliable"]
    }
}

fn intelligence_weight(mode: &str) -> f64 {
    match mode {
        "coding" | "document" | "slides" => 0.62,
        "research" | "spreadsheet" => 0.52,
        _ => 0.42,
    }
}

fn normalized(rank: i64, worst: i64) -> f64 {
    if worst <= 1 {
        return 0.0;
    }
    (rank.max(1) as f64 / worst as f64).clamp(0.0, 1.0)
}

/// Orders candidates for the chosen strategy. Lower ranks score higher, a model
/// with recent failures scores lower, and the mode decides how much raw
/// intelligence matters compared with speed.
pub fn order(mut routes: Vec<RouteRow>, strategy: Strategy, mode: &str) -> Vec<RouteRow> {
    let worst_intelligence = routes.iter().map(|r| r.intelligence_rank).max().unwrap_or(1);
    let worst_speed = routes.iter().map(|r| r.speed_rank).max().unwrap_or(1);

    let score = |route: &RouteRow| -> f64 {
        let intelligence = 1.0 - normalized(route.intelligence_rank, worst_intelligence);
        let speed = 1.0 - normalized(route.speed_rank, worst_speed);
        let reliability = 1.0 / (1.0 + route.failures as f64);
        match strategy {
            Strategy::Smartest => intelligence * 1.0 + reliability * 0.05,
            Strategy::Fastest => speed * 1.0 + reliability * 0.05,
            Strategy::Reliable => reliability * 1.0 + intelligence * 0.2 + speed * 0.1,
            Strategy::Balanced => {
                let weight = intelligence_weight(mode);
                intelligence * weight + speed * (0.85 - weight) + reliability * 0.3
            }
        }
    };

    routes.sort_by(|a, b| {
        score(b)
            .partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.platform.cmp(&b.platform))
            .then_with(|| a.model_id.cmp(&b.model_id))
    });
    routes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(platform: &str, model: &str, intelligence: i64, speed: i64, failures: i64) -> RouteRow {
        RouteRow {
            platform: platform.to_string(),
            base_url: "https://example.test/v1".to_string(),
            model_id: model.to_string(),
            display_name: model.to_string(),
            intelligence_rank: intelligence,
            speed_rank: speed,
            keyless: true,
            key_id: None,
            key_secret: None,
            failures,
        }
    }

    #[test]
    fn smartest_prefers_the_best_rank() {
        let routes = vec![
            route("a", "small", 90, 1, 0),
            route("b", "large", 1, 90, 0),
        ];
        let ordered = order(routes, Strategy::Smartest, "chat");
        assert_eq!(ordered[0].model_id, "large");
    }

    #[test]
    fn fastest_prefers_the_fast_rank() {
        let routes = vec![
            route("a", "slow", 1, 90, 0),
            route("b", "quick", 90, 1, 0),
        ];
        let ordered = order(routes, Strategy::Fastest, "chat");
        assert_eq!(ordered[0].model_id, "quick");
    }

    #[test]
    fn reliable_avoids_models_that_keep_failing() {
        let routes = vec![
            route("a", "flaky", 1, 1, 7),
            route("b", "steady", 40, 40, 0),
        ];
        let ordered = order(routes, Strategy::Reliable, "chat");
        assert_eq!(ordered[0].model_id, "steady");
    }

    #[test]
    fn balanced_keeps_coding_on_the_smarter_model() {
        let routes = vec![
            route("a", "quick", 80, 1, 0),
            route("b", "deep", 1, 80, 0),
        ];
        let ordered = order(routes, Strategy::Balanced, "coding");
        assert_eq!(ordered[0].model_id, "deep");
    }

    #[test]
    fn strategies_round_trip_through_strings() {
        for strategy in Strategy::all() {
            assert_eq!(Strategy::parse(strategy).as_str(), strategy);
        }
        assert_eq!(Strategy::parse("nonsense").as_str(), "balanced");
    }
}
