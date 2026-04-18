use galaxy_code_features::FEATURES;
use lazy_static::lazy_static;
use rand::Rng;

const RAW_TOOLTIPS: &str = include_str!("../tooltips.txt");

lazy_static! {
    static ref ALL_TOOLTIPS: Vec<&'static str> = {
        let mut tips: Vec<&str> = RAW_TOOLTIPS
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();
        tips.extend(experimental_tooltips());
        tips
    };
}

fn experimental_tooltips() -> Vec<&'static str> {
    FEATURES
        .iter()
        .filter_map(|spec| spec.stage.experimental_announcement())
        .collect()
}

/// Pick a random tooltip to show to the user when starting GalaxyCode.
pub(crate) fn get_tooltip() -> Option<String> {
    let mut rng = rand::rng();
    if ALL_TOOLTIPS.is_empty() {
        None
    } else {
        ALL_TOOLTIPS
            .get(rng.random_range(0..ALL_TOOLTIPS.len()))
            .copied()
            .map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn random_tooltip_returns_some_tip_when_available() {
        let mut rng = StdRng::seed_from_u64(42);
        assert!(!ALL_TOOLTIPS.is_empty());
        assert!(
            ALL_TOOLTIPS
                .get(rng.random_range(0..ALL_TOOLTIPS.len()))
                .is_some()
        );
    }
}
