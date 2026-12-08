// The per-chat Deliverables panel (app/chat/deliverables); `Translations.deliverables`.
export interface DeliverablesTranslations {
  /** Panel title. */
  title: string
  /** Toggle while the panel is closed. */
  show: string
  /** Toggle / close control while the panel is open. */
  hide: string
  /** Accessible name of the dot on the toggle when a deliverable arrived unseen. */
  unseen: string
  /** A deliverable still being worked on during a running turn. */
  updating: string
  done: string
  /** End of the progress bar: the value aimed for. */
  target: (value: string) => string
  /** A filmstrip thumbnail's accessible name. */
  frame: (index: number, total: number) => string
}
