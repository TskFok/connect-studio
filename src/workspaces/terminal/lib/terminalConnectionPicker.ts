export const TERMINAL_CONNECTION_PICKER_SCROLL_CLASS =
  "max-h-[45vh] overflow-y-auto overscroll-contain pr-1";

export interface TerminalConnectionPickerCardState {
  cardClassName: string;
  iconWrapClassName: string;
  iconClassName: string;
  badgeLabel: string | null;
}

export function getTerminalConnectionPickerCardState(
  isImportant: boolean
): TerminalConnectionPickerCardState {
  if (isImportant) {
    return {
      cardClassName: "border-2 border-warning shadow-sm hover:shadow-md",
      iconWrapClassName: "bg-warning-soft",
      iconClassName: "text-warning",
      badgeLabel: "重点",
    };
  }

  return {
    cardClassName: "border hover:bg-surface-subtle",
    iconWrapClassName: "bg-muted",
    iconClassName: "text-muted-foreground",
    badgeLabel: null,
  };
}

export function shouldCloseTerminalConnectionPickerOnTerminalPointerDown(
  isPickerOpen: boolean
): boolean {
  return isPickerOpen;
}
