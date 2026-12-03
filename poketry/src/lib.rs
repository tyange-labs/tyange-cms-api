pub mod analysis;
pub mod evolution;
pub mod fix;
pub mod moves;
pub mod offense;
pub mod pokemon;
pub mod types;

pub use analysis::{
    SlotPick, SlotPlan, Swap, WeakSpotFix, Weakness, defense_multiplier, is_caution, is_danger,
    multiplier_for, recommend_fixes, recommend_slots, recommend_swap, team_score, team_weakness,
    weak_spot, weakness_of,
};
pub use evolution::{EvolutionNode, chain_of, evolutions};
pub use fix::{FixMember, FixOption, WeakFix, recommend_weak_fixes};
pub use moves::{DamageClass, Learn, Move, find_move, learnable, learnset, moves};
pub use offense::{
    Coverage, Defender, best_multiplier, candidates, coverage_of, defenders, recommend_moves,
    recommend_team_moves,
};
pub use pokemon::{
    Pokemon, UnknownPokemon, UnknownPokemonId, find, find_by_id, find_team, find_team_by_ids,
    pokedex,
};
pub use types::{Type, effectiveness};
