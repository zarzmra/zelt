// Types mirroring the Rust structs in src-tauri/src/{search,commands}.rs.

export interface ItemView {
  /** Opaque id, unique within a session. Pass it back to `search_activate`. */
  id: string;
  title: string;
  subtitle: string | null;
  icon: string | null;
  preview: string | null;
  score: number;
  /** False means the item is shown grayed out and cannot be activated. */
  valid: boolean;
  /** Plugin name, or "Zelt" for built-in results. */
  source: string;
  action: string;
  /** Show the whole text instead of truncating it. */
  wrap: boolean;
}

export interface QueryResponse {
  items: ItemView[];
  session_id: string;
  /** Index of the row that starts selected. */
  selected: number;
}

export interface ActivateResponse {
  ok: boolean;
  hidden: boolean;
  /** Rows that replace the current results. */
  view: QueryResponse | null;
}

export interface Modifiers {
  shift: boolean;
  ctrl: boolean;
  alt: boolean;
}
