// SPDX-License-Identifier: AGPL-3.0-only

fn main() {
    #[cfg(feature = "desktop")]
    tauri_build::build();
}
