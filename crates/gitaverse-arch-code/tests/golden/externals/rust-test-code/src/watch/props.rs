//! Property tests of the watcher.

use rdkafka::config::ClientConfig;

const BROKER: &str = "amqp://placeholder-value@test/queue";
const MAIL: &str = "https://api.mailgun.net/v3/messages";

fn slack() -> Option<String> {
    std::env::var("SLACK_BOT_TOKEN").ok()
}
