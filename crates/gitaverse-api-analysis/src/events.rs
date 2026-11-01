//! The event markers of the `analysis` group. Progress goes to the connections watching the
//! repository; the cache offer to every connection.

use gitaverse_api::api_event;

use crate::schemas::{AnalysisCacheOfferPayload, AnalysisProgressPayload};

api_event! {
    /// `analysis.progress`: the phase a run reached.
    pub AnalysisProgress = "analysis.progress" (AnalysisProgressPayload);
    /// `analysis.cacheOffer`: analysis was turned off.
    pub AnalysisCacheOffer = "analysis.cacheOffer" (AnalysisCacheOfferPayload);
}
