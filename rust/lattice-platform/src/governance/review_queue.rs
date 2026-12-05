use axum::routing::{get, post};
use axum::Router;

pub use lattice_platform_core::governance::review_queue::*;

mod handlers;

use handlers::{
    approve_item, bulk_approve, bulk_dismiss, create_item, dismiss_item, get_item, list_items,
    review_counts, run_now_item, snooze_item, unsnooze_item,
};

pub fn router(state: GovernanceState) -> Router {
    Router::new()
        .route("/automation/reviews", get(list_items).post(create_item))
        .route("/automation/reviews/counts", get(review_counts))
        .route("/automation/reviews/bulk/approve", post(bulk_approve))
        .route("/automation/reviews/bulk/dismiss", post(bulk_dismiss))
        .route("/automation/reviews/{item_id}", get(get_item))
        .route("/automation/reviews/{item_id}/approve", post(approve_item))
        .route("/automation/reviews/{item_id}/dismiss", post(dismiss_item))
        .route("/automation/reviews/{item_id}/snooze", post(snooze_item))
        .route(
            "/automation/reviews/{item_id}/unsnooze",
            post(unsnooze_item),
        )
        .route("/automation/reviews/{item_id}/run_now", post(run_now_item))
        .with_state(state)
}
