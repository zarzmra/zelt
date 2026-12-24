import type { Modifiers } from "./types";

export interface SearchInputHandlers {
  /** Debounced: fires once the user pauses typing. */
  onQuery(query: string): void;
  /** `+1` for Down, `-1` for Up. */
  onMove(delta: number): void;
  onActivate(modifiers: Modifiers): void;
  onEscape(): void;
}

const DEBOUNCE_MS = 50;

/**
 * Owns the text input: debouncing and Zelt's keyboard shortcuts
 * (Up, Down, Enter, Escape). Keys are listened for on the document so
 * navigation keeps working even if a click moved focus off the input.
 */
export class SearchInput {
  private timer: number | undefined;

  constructor(
    private readonly input: HTMLInputElement,
    private readonly handlers: SearchInputHandlers,
  ) {
    input.addEventListener("input", () => this.scheduleQuery());
    document.addEventListener("keydown", (event) => this.onKeyDown(event));
  }

  get value(): string {
    return this.input.value;
  }

  focus(): void {
    this.input.focus();
    this.input.select();
  }

  /** Empties the field and cancels any pending query. */
  clear(): void {
    window.clearTimeout(this.timer);
    this.input.value = "";
  }

  /** Mirrors the active result for assistive technology. */
  setActiveDescendant(id: string | null): void {
    if (id) {
      this.input.setAttribute("aria-activedescendant", id);
    } else {
      this.input.removeAttribute("aria-activedescendant");
    }
  }

  private scheduleQuery(): void {
    window.clearTimeout(this.timer);
    this.timer = window.setTimeout(() => this.handlers.onQuery(this.input.value), DEBOUNCE_MS);
  }

  private onKeyDown(event: KeyboardEvent): void {
    // Ignore keys that belong to an IME composition (e.g. confirming a candidate).
    if (event.isComposing) return;

    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        this.handlers.onMove(1);
        break;
      case "ArrowUp":
        event.preventDefault();
        this.handlers.onMove(-1);
        break;
      case "Enter":
        event.preventDefault();
        // A held key must not walk through a confirmation.
        if (event.repeat) break;
        this.handlers.onActivate({
          shift: event.shiftKey,
          ctrl: event.ctrlKey || event.metaKey,
          alt: event.altKey,
        });
        break;
      case "Escape":
        event.preventDefault();
        this.handlers.onEscape();
        break;
    }
  }
}
