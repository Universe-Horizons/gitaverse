//! Watches the shop's orders and tells the payment service.

#[cfg(test)] mod props;

use redis::Client;

/// The payment service.
const PAYMENTS: &str = "https://api.stripe.com/v1/charges";

/// A watcher of the orders table.
pub struct Watcher {
    client: Client,
    store: &'static str,
}

impl Watcher {
    /// A watcher of the shop's database.
    pub fn new(client: Client) -> Self {
        Self { client, store: "postgres://db.internal/shop" }
    }

    #[cfg(test)]
    fn fake() -> Self {
        let _ = mongodb::options::ClientOptions::default();
        let _ = std::env::var("TWILIO_AUTH_TOKEN");
        let _ = "https://api.paypal.com/v1/payments";
        Self { client: Client::open("mysql://placeholder-value@test/db").unwrap(), store: "" }
    }

    /// The key of the mail service.
    pub fn mail_key(&self) -> Option<String> {
        std::env::var("SENDGRID_API_KEY").ok()
    }

    /// Where the payments go.
    pub fn payments(&self) -> &'static str {
        PAYMENTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fake_store() {
        let _ = mongodb::Client::with_uri_str("mongodb://placeholder-value@test/db");
        let _ = std::env::var("TWILIO_ACCOUNT_SID");
        let _ = "https://api.paypal.com/v1/orders";
        assert!(Watcher::fake().store.is_empty());
    }
}
