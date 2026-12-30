//! Modern multi-tier AI commander for Gaseous Orbs!.

pub mod ai;
pub mod ai_common;
pub mod ai_freight;
pub mod ai_profile;
pub mod ai_t1;
pub mod ai_t2;
pub mod ai_t3;
pub mod ai_t4;
pub mod ai_yards;
pub mod ar_vcr;
pub mod forts;
pub mod gates;
pub mod lean_battleship;
pub mod habitats;
pub mod rhythm;

pub use ai::{
    plan_turn, plan_turn_with_difficulty, plan_turn_with_profile, profile_for, AiArchetype,
    AiProfile,
};
