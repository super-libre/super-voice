// SPDX-License-Identifier: GPL-3.0-only
//! `/settings/ready_notifications` — whether a desktop notification says when
//! the models are ready.

settings_getter!(
    get_ready_notifications -> bool,
    "/settings/ready_notifications",
    "get_ready_notifications",
    |resp| resp.ready_notifications.unwrap_or(true)
);
settings_setter!(
    set_ready_notifications,
    enabled: bool,
    "/settings/ready_notifications",
    "enabled",
    "set_ready_notifications"
);
