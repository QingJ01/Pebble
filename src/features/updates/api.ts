import { invoke } from "@tauri-apps/api/core";

/** `commands::health::UpdateInfo`: the latest GitHub release against this build. */
export interface UpdateInfo {
  current_version: string;
  latest_version: string;
  /** A page under github.com/QingJ01/Pebble/releases. */
  release_url: string;
  is_newer: boolean;
}

export const RELEASES_URL = "https://github.com/QingJ01/Pebble/releases";

/** Ask GitHub (through the global proxy) whether a newer release exists. */
export const checkForUpdate = () => invoke<UpdateInfo>("check_for_update");
