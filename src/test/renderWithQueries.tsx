import { QueryClientProvider } from "@tanstack/react-query";
import { render as renderBare, type RenderOptions } from "@testing-library/react";
import type { ReactNode } from "react";
import { queryClient } from "../lib/queryClient";

function Queries({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>;
}

/** 与 Testing Library 的 render 相同，外加应用最外层提供的 QueryClientProvider。 */
export function render(ui: ReactNode, options?: Omit<RenderOptions, "queries" | "wrapper">) {
  return renderBare(ui, { ...options, wrapper: Queries });
}
