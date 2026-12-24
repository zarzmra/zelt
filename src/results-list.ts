import type { ItemView } from "./types";

export interface ResultsListHandlers {
  /** The user clicked a result. */
  onActivate(index: number): void;
}

/**
 * Renders result items and tracks the selected one. All text is written with
 * `textContent`, never `innerHTML`: titles come from plugins and must be
 * treated as untrusted.
 */
export class ResultsList {
  private items: ItemView[] = [];
  private selected = 0;
  /** Last pointer position seen, to tell real movement from new content. */
  private pointer: string | null = null;

  constructor(
    private readonly list: HTMLElement,
    private readonly handlers: ResultsListHandlers,
  ) {
    list.addEventListener("click", (event) => {
      const index = this.indexOf(event.target);
      if (index !== -1) this.handlers.onActivate(index);
    });
    // `mousemove` rather than `mouseover`: scrolling with the keyboard moves
    // rows under a stationary cursor and must not steal the selection.
    // Rows appearing under a resting pointer can fire it too, which must not
    // move the selection off a "Cancel" row.
    list.addEventListener("mousemove", (event) => {
      const pointer = `${event.screenX},${event.screenY}`;
      const moved = this.pointer !== null && this.pointer !== pointer;
      this.pointer = pointer;
      if (!moved) return;
      const index = this.indexOf(event.target);
      if (index !== -1 && index !== this.selected) this.select(index, false);
    });
  }

  get length(): number {
    return this.items.length;
  }

  get selectedItem(): ItemView | undefined {
    return this.items[this.selected];
  }

  get selectedElementId(): string | null {
    return this.items.length > 0 ? rowId(this.selected) : null;
  }

  /**
   * Shows `items` from the top, with `selected` highlighted. It is not
   * scrolled into view, so a review is read from its first line.
   */
  setItems(items: ItemView[], selected = 0): void {
    this.items = items;
    this.selected = 0;
    this.list.replaceChildren(...items.map((item, index) => this.renderRow(item, index)));
    this.list.scrollTop = 0;
    this.select(selected < items.length ? selected : 0, false);
  }

  /** Moves the selection, wrapping around at both ends. */
  move(delta: number): void {
    if (this.items.length === 0) return;
    this.select((this.selected + delta + this.items.length) % this.items.length, true);
  }

  /** Selects the row at `index` (used for clicks). */
  setSelected(index: number): void {
    if (index >= 0 && index < this.items.length) this.select(index, false);
  }

  private select(index: number, scroll: boolean): void {
    const rows = this.list.children;
    rows[this.selected]?.setAttribute("aria-selected", "false");
    this.selected = index;
    const row = rows[index];
    row?.setAttribute("aria-selected", "true");
    if (scroll) row?.scrollIntoView({ block: "nearest" });
  }

  private indexOf(target: EventTarget | null): number {
    const row = target instanceof Element ? target.closest("li") : null;
    return row ? Array.prototype.indexOf.call(this.list.children, row) : -1;
  }

  private renderRow(item: ItemView, index: number): HTMLLIElement {
    const row = document.createElement("li");
    row.id = rowId(index);
    row.className = "result";
    row.setAttribute("role", "option");
    row.setAttribute("aria-selected", "false");
    if (item.wrap) row.classList.add("result--wrap");
    if (!item.valid) {
      row.classList.add("result--disabled");
      row.setAttribute("aria-disabled", "true");
    }

    row.append(renderIcon(item));

    const text = document.createElement("div");
    text.className = "result__text";
    const title = document.createElement("span");
    title.className = "result__title";
    title.textContent = item.title;
    text.append(title);
    if (item.subtitle) {
      const subtitle = document.createElement("span");
      subtitle.className = "result__subtitle";
      subtitle.textContent = item.subtitle;
      text.append(subtitle);
    }
    row.append(text);
    return row;
  }
}

function rowId(index: number): string {
  return `result-${index}`;
}

/**
 * Icons are either an inline image (`data:image/...`) or a letter badge.
 * `builtin:<name>` icons fall back to the badge until an icon set ships.
 */
function renderIcon(item: ItemView): HTMLElement {
  if (item.icon?.startsWith("data:image/")) {
    const img = document.createElement("img");
    img.className = "result__icon";
    img.alt = "";
    // A broken image gives way to the badge.
    img.addEventListener("error", () => img.replaceWith(renderBadge(item)));
    img.src = item.icon;
    return img;
  }
  return renderBadge(item);
}

function renderBadge(item: ItemView): HTMLElement {
  const badge = document.createElement("span");
  badge.className = "result__icon result__icon--badge";
  badge.setAttribute("aria-hidden", "true");
  badge.textContent = Array.from(item.title.trim())[0]?.toUpperCase() ?? "?";
  return badge;
}
