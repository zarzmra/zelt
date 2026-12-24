import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ResultsList } from "./results-list";
import { SearchInput } from "./search-input";
import type { ActivateResponse, Modifiers, QueryResponse } from "./types";

/** Window events emitted by the Rust core (src-tauri/src/window.rs). */
const EVENT_SHOW = "zelt:show";
const EVENT_HIDE = "zelt:hide";

/** How long the "Copied" badge stays up before the window hides. */
const COPIED_MS = 450;

function requireElement<T extends HTMLElement>(id: string): T {
  const element = document.getElementById(id);
  if (!element) throw new Error(`missing #${id} in index.html`);
  return element as T;
}

/**
 * Wires the DOM to the Rust core. State lives here only as long as the
 * window is open: it is wiped on every show and hide.
 */
export class App {
  private readonly shell = requireElement("shell");
  private readonly status = requireElement("status");
  private readonly spinner = requireElement("spinner");
  private readonly copied = requireElement("copied");
  private readonly list: ResultsList;
  private readonly input: SearchInput;

  private sessionId = "";
  /** Incremented per query; responses for older tickets are dropped. */
  private ticket = 0;
  private lastHeight = 0;
  /** Pending hide that follows the "Copied" badge. */
  private copiedTimer: number | undefined;
  /** An activation is running, such as a download. */
  private busy = false;

  constructor() {
    this.list = new ResultsList(requireElement("results"), {
      onActivate: (index) => {
        this.list.setSelected(index);
        void this.activate({ shift: false, ctrl: false, alt: false });
      },
    });
    this.input = new SearchInput(requireElement<HTMLInputElement>("search"), {
      onQuery: (query) => void this.search(query),
      onMove: (delta) => {
        this.list.move(delta);
        this.input.setActiveDescendant(this.list.selectedElementId);
      },
      onActivate: (modifiers) => void this.activate(modifiers),
      onEscape: () => void this.hide(),
    });
  }

  async start(): Promise<void> {
    // Content is cleared on hide, not on show, so the pre-warmed window comes
    // up already empty and sized.
    await listen(EVENT_SHOW, () => {
      this.shell.classList.add("shell--enter");
      this.input.focus();
    });
    await listen(EVENT_HIDE, () => {
      this.shell.classList.remove("shell--enter");
      this.reset();
    });
    this.reset();
  }

  /** Back to the empty state. Also invalidates any query still in flight. */
  private reset(): void {
    this.ticket += 1;
    this.sessionId = "";
    this.setLoading(false);
    this.clearCopied();
    this.input.clear();
    this.input.setActiveDescendant(null);
    this.list.setItems([]);
    this.setStatus("");
    this.syncHeight();
  }

  private async search(query: string): Promise<void> {
    const ticket = ++this.ticket;
    this.clearCopied();
    if (query.trim() === "") {
      this.setLoading(false);
      this.sessionId = "";
      this.list.setItems([]);
      this.input.setActiveDescendant(null);
      this.setStatus("");
      this.syncHeight();
      return;
    }
    this.setLoading(true);
    try {
      const response = await invoke<QueryResponse>("search_query", { query });
      if (ticket !== this.ticket) return; // a newer query or a hide superseded this one
      this.show(response);
      this.setStatus(response.items.length === 0 ? "No results" : "");
    } catch (error) {
      if (ticket !== this.ticket) return;
      this.list.setItems([]);
      this.input.setActiveDescendant(null);
      this.setStatus(`Search failed: ${String(error)}`);
    }
    this.setLoading(false);
    this.syncHeight();
  }

  private async activate(modifiers: Modifiers): Promise<void> {
    const item = this.list.selectedItem;
    if (!item || !item.valid || this.busy) return;
    this.busy = true;
    const ticket = this.ticket;
    this.setStatus("");
    this.setLoading(true);
    try {
      const response = await invoke<ActivateResponse>("search_activate", {
        itemId: item.id,
        sessionId: this.sessionId,
        modifiers,
      });
      // The core leaves the window up after a copy so the badge can be seen.
      if (ticket !== this.ticket) return; // typed or hidden meanwhile
      if (response.view) {
        this.show(response.view);
        this.syncHeight();
      } else if (item.action === "copy_text" && !response.hidden) {
        this.showCopied();
      }
    } catch (error) {
      if (ticket !== this.ticket) return;
      this.setStatus(String(error));
      this.syncHeight();
    } finally {
      this.busy = false;
      if (ticket === this.ticket) this.setLoading(false);
    }
  }

  private show(response: QueryResponse): void {
    this.sessionId = response.session_id;
    this.list.setItems(response.items, response.selected);
    this.input.setActiveDescendant(this.list.selectedElementId);
  }

  private showCopied(): void {
    this.clearCopied();
    this.copied.hidden = false;
    this.copiedTimer = window.setTimeout(() => void this.hide(), COPIED_MS);
  }

  private clearCopied(): void {
    window.clearTimeout(this.copiedTimer);
    this.copied.hidden = true;
  }

  private setLoading(loading: boolean): void {
    this.spinner.hidden = !loading;
  }

  private async hide(): Promise<void> {
    await invoke("window_hide");
  }

  private setStatus(message: string): void {
    this.status.textContent = message;
    this.status.hidden = message === "";
  }

  /** Asks the core to resize the window to fit the rendered content. */
  private syncHeight(): void {
    // Measured synchronously (this forces layout): animation frames do not run
    // while the window is hidden, which would delay the resize until the next
    // show and make it visible.
    const height = Math.ceil(this.shell.getBoundingClientRect().height);
    if (height === this.lastHeight) return;
    this.lastHeight = height;
    void invoke("window_resize", { height });
  }
}
