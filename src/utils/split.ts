export interface SplitController {
  set: (val: number) => void;
}

export function makeSplit(
  gutter: HTMLElement | null,
  storageKey: string,
  defaultPct: number,
  minPct: number,
  maxPct: number,
): SplitController | null {
  if (!gutter) return null;
  const top = gutter.previousElementSibling as HTMLElement | null;
  const box = gutter.parentElement;
  if (!top || !box) return null;

  const tip = gutter.querySelector<HTMLElement>(".tip");
  let value = defaultPct;

  try {
    const saved = parseFloat(localStorage.getItem(storageKey) ?? "");
    if (!Number.isNaN(saved)) value = saved;
  } catch {
    // Ignore storage errors in restricted webviews.
  }

  function apply(val: number, save: boolean): void {
    value = Math.min(maxPct, Math.max(minPct, Math.round(val * 10) / 10));
    top!.style.setProperty("--split", `${value}%`);
    gutter!.setAttribute("aria-valuenow", String(Math.round(value)));
    gutter!.setAttribute("aria-valuemin", String(minPct));
    gutter!.setAttribute("aria-valuemax", String(maxPct));
    if (tip) {
      tip.textContent = `${Math.round(value)} / ${100 - Math.round(value)}`;
    }
    if (save) {
      try {
        localStorage.setItem(storageKey, String(value));
      } catch {
        // Ignore storage errors.
      }
    }
  }

  function fromY(clientY: number): number {
    const rect = box!.getBoundingClientRect();
    const gHeight = gutter!.offsetHeight;
    return ((clientY - rect.top - gHeight / 2) / (rect.height - gHeight)) * 100;
  }

  function stop(e: Event): void {
    e.preventDefault();
    e.stopPropagation();
  }

  gutter.addEventListener("pointerdown", (e: PointerEvent) => {
    if (e.button !== 0) return;
    try {
      gutter.setPointerCapture(e.pointerId);
    } catch {
      // Ignore capture errors.
    }
    gutter.classList.add("is-drag");
    document.body.classList.add("is-resizing");
    e.preventDefault();
  });

  gutter.addEventListener("pointermove", (e: PointerEvent) => {
    if (!gutter.classList.contains("is-drag")) return;
    apply(fromY(e.clientY), false);
  });

  function end(): void {
    if (!gutter!.classList.contains("is-drag")) return;
    gutter!.classList.remove("is-drag");
    document.body.classList.remove("is-resizing");
    apply(value, true);
  }

  gutter.addEventListener("pointerup", end);
  gutter.addEventListener("pointercancel", end);
  gutter.addEventListener("dblclick", () => apply(defaultPct, true));

  gutter.addEventListener("keydown", (e: KeyboardEvent) => {
    const step = e.shiftKey ? 10 : 2;
    if (e.key === "ArrowUp") {
      apply(value - step, true);
      stop(e);
    } else if (e.key === "ArrowDown") {
      apply(value + step, true);
      stop(e);
    } else if (e.key === "Home") {
      apply(minPct, true);
      stop(e);
    } else if (e.key === "End") {
      apply(maxPct, true);
      stop(e);
    } else if (e.key === "Enter" || e.key === " ") {
      apply(defaultPct, true);
      stop(e);
    }
  });

  apply(value, false);
  return {
    set(val: number) {
      apply(val, false);
    },
  };
}
