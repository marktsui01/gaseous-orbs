//! The house Standard AI as a bot that plays any race. `legacy.sh` freezes builds of it.

fn main() {
    bot_kit::run(|turn, _| {
        (
            bot_kit::house_orders(turn, bot_kit::AiDifficulty::Standard),
            None,
        )
    });
}
