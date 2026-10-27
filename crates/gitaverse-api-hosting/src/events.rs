//! The event markers of the hosting group, in the TS order of `eventSchemas`. They keep the
//! services' own names; a client subscribes with `client.on::<OauthCompleted>(..)`.

use gitaverse_api::api_event;

use crate::schemas::{
    AccountConnectedPayload, AccountDisconnectedPayload, AccountUpdatedPayload,
    CircuitClosedPayload, CircuitHalfOpenedPayload, CircuitOpenedPayload, OauthCompletedPayload,
    OauthFailedPayload, OauthStartedPayload,
};

api_event! {
    /// `oauth.started`: a sign-in flow runs (the same info `hosting.oauth.start` answered).
    pub OauthStarted = "oauth.started" (OauthStartedPayload);
    /// `oauth.completed`: a flow connected an account.
    pub OauthCompleted = "oauth.completed" (OauthCompletedPayload);
    /// `oauth.failed`: a flow failed or was cancelled.
    pub OauthFailed = "oauth.failed" (OauthFailedPayload);
    /// `account.connected`.
    pub AccountConnected = "account.connected" (AccountConnectedPayload);
    /// `account.updated`.
    pub AccountUpdated = "account.updated" (AccountUpdatedPayload);
    /// `account.disconnected`.
    pub AccountDisconnected = "account.disconnected" (AccountDisconnectedPayload);
    /// `circuit.opened`: calls to a provider fail fast until `retryAt`.
    pub CircuitOpened = "circuit.opened" (CircuitOpenedPayload);
    /// `circuit.halfOpened`: the next call is the probe.
    pub CircuitHalfOpened = "circuit.halfOpened" (CircuitHalfOpenedPayload);
    /// `circuit.closed`: calls pass again.
    pub CircuitClosed = "circuit.closed" (CircuitClosedPayload);
}
