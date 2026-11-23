/** Desktop menu model, shared by the shell's menu bar. */
export interface MenuItem {
  label: string;
  /** Shortcut hint shown on the right. */
  shortcut?: string;
  /** Renders a check mark in the gutter. */
  checked?: boolean;
  disabled?: boolean;
  /** Draws a separator above this item. */
  separated?: boolean;
  action: () => void;
}

export interface Menu {
  label: string;
  items: MenuItem[];
}
