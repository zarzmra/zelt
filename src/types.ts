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
  /** Plugin name, or "launcher" for built-in results. */
  source: string;
  action: string;
}

export interface QueryResponse {
  items: ItemView[];
  session_id: string;
}

export interface ActivateResponse {
  ok: boolean;
  hidden: boolean;
}

export interface Modifiers {
  shift: boolean;
  ctrl: boolean;
  alt: boolean;
}
