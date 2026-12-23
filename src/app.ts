import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ResultsList } from "./results-list";
import { SearchInput } from "./search-input";
import type { ActivateResponse, Modifiers, QueryResponse } from "./types";

/** Window events emitted by the Rust core (src-tauri/src/window.rs). */
const EVENT_SHOW = "launcher:show";
const EVENT_HIDE = "launcher:hide";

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
  private readonly list: ResultsList;
  private readonly input: SearchInput;

  private sessionId = "";
  /** Incremented per query; responses for older tickets are dropped. */
  private ticket = 0;
  private lastHeight = 0;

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
    await listen(EVENT_SHOW, () => {
      this.reset();
      this.input.focus();
    });
    await listen(EVENT_HIDE, () => this.reset());
    this.reset();
  }

  /** Back to the empty state. Also invalidates any query still in flight. */
  private reset(): void {
    this.ticket += 1;
    this.sessionId = "";
    this.input.clear();
    this.input.setActiveDescendant(null);
    this.list.setItems([]);
    this.setStatus("");
    this.syncHeight();
  }

  private async search(query: string): Promise<void> {
    const ticket = ++this.ticket;
    if (query.trim() === "") {
      this.sessionId = "";
      this.list.setItems([]);
      this.input.setActiveDescendant(null);
      this.setStatus("");
      this.syncHeight();
      return;
    }
    try {
      const response = await invoke<QueryResponse>("search_query", { query });
      if (ticket !== this.ticket) return; // a newer query or a hide superseded this one
      this.sessionId = response.session_id;
      this.list.setItems(response.items);
      this.input.setActiveDescendant(this.list.selectedElementId);
      this.setStatus(response.items.length === 0 ? "No results" : "");
    } catch (error) {
      if (ticket !== this.ticket) return;
      this.list.setItems([]);
      this.input.setActiveDescendant(null);
      this.setStatus(`Search failed: ${String(error)}`);
    }
    this.syncHeight();
  }

  private async activate(modifiers: Modifiers): Promise<void> {
    const item = this.list.selectedItem;
    if (!item || !item.valid) return;
    try {
      await invoke<ActivateResponse>("search_activate", {
        itemId: item.id,
        sessionId: this.sessionId,
        modifiers,
      });
    } catch (error) {
      this.setStatus(String(error));
      this.syncHeight();
    }
  }

  private async hide(): Promise<void> {
    await invoke("launcher_hide");
  }

  private setStatus(message: string): void {
    this.status.textContent = message;
    this.status.hidden = message === "";
  }

  /** Asks the core to resize the window to fit the rendered content. */
  private syncHeight(): void {
    requestAnimationFrame(() => {
      const height = Math.ceil(this.shell.getBoundingClientRect().height);
      if (height === this.lastHeight) return;
      this.lastHeight = height;
      void invoke("launcher_resize", { height });
    });
  }
}
