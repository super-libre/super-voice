// SPDX-License-Identifier: GPL-3.0-only
use super::super::wire::ReadyNotificationsState;

settings_toggle!(
    set_ready_notifications,
    ReadyNotificationsBody,
    "set_ready_notifications",
    "/settings/ready_notifications",
    ReadyNotificationsState,
    "Turn the notification that models are ready on or off",
    "When on, a desktop notification says when speech to text or text to speech is ready: \
after the daemon starts and loads the selected models, and after a model is loaded, \
switched or moved to another device. It is sent once per feature, when every selected \
stage is up, and names the models in memory. A model loaded on demand or reloaded in \
place is not announced, nor is a load that fails, nor a request for the model already \
loaded. It is only ever a desktop notification, whatever `/settings/notification_method` says, so nothing shows on Windows, which has \
none yet. On by default."
);
settings_dispatch!(
    get_ready_notifications,
    "get_ready_notifications",
    get "/settings/ready_notifications",
    ReadyNotificationsState,
    "Read whether the user is told when models are ready",
    "Answers with the current state, on by default. How failures are announced is \
`/settings/notification_method`, and neither setting affects the other."
);
