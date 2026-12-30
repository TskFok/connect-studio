import type { ReactNode } from "react";

/* 外壳专用图标，线条粗细与顶栏字号匹配，由 .ic 统一描边。 */
const PATHS = {
  db: <><ellipse cx="8" cy="4" rx="5" ry="2" /><path d="M3 4v8c0 1.1 2.2 2 5 2s5-.9 5-2V4" /><path d="M3 8c0 1.1 2.2 2 5 2s5-.9 5-2" /></>,
  search: <><circle cx="7" cy="7" r="4" /><path d="M10.2 10.2L14 14" /></>,
  sidebar: <><rect x="2" y="2.5" width="12" height="11" rx="2" /><path d="M6 2.5v11" /></>,
  backup: <path d="M6 11H3.5a2.5 2.5 0 0 1-.3-5A4.5 4.5 0 0 1 12 5a3 3 0 0 1 .5 6H10M8 7v7m-2-2 2 2 2-2" />,
  info: <><circle cx="8" cy="8" r="6" /><path d="M8 7.5V11M8 5v.01" /></>,
  sun: <><circle cx="8" cy="8" r="3" /><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1" /></>,
  moon: <path d="M13.2 10.1A5.6 5.6 0 0 1 5.9 2.8a5.6 5.6 0 1 0 7.3 7.3z" />,
} satisfies Record<string, ReactNode>;

export function ShellIcon({ name }: { name: keyof typeof PATHS }) {
  return <svg className="ic" viewBox="0 0 16 16" aria-hidden="true">{PATHS[name]}</svg>;
}
