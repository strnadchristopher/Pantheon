// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const apiMocks = vi.hoisted(() => ({
  getActionStatus: vi.fn(),
  getToolsetConfig: vi.fn(),
  runToolsetPostSetup: vi.fn(async () => ({ ok: true })),
}));
vi.mock("@/lib/api", () => ({ api: apiMocks }));

import { ToolsetConfigDrawer } from "./ToolsetConfigDrawer";

const toolset = {
  name: "browser",
  label: "Browser",
  description: "",
  platform: "cli",
  platform_label: "CLI",
  enabled: true,
  configured: false,
  tools: [],
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  apiMocks.getToolsetConfig.mockResolvedValue({
    name: "browser",
    has_category: true,
    active_provider: "local",
    providers: [
      {
        name: "local",
        badge: "",
        tag: "",
        env_vars: [],
        post_setup: "made_up_hook",
        requires_nous_auth: false,
        is_active: true,
      },
    ],
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it("refreshes the parent once when post-setup finishes", async () => {
  const refreshed = vi.fn();
  // Like SkillsPage, which React Compiler skips: refreshing re-renders the parent,
  // and every render passes a new onChanged.
  function Parent() {
    "use no memo";
    const [, setRefreshes] = useState(0);
    return (
      <ToolsetConfigDrawer
        toolset={toolset}
        onClose={() => {}}
        onChanged={() => {
          refreshed();
          setRefreshes((n) => n + 1);
        }}
      />
    );
  }
  apiMocks.getActionStatus
    .mockResolvedValueOnce({ lines: ["installing"], running: true, exit_code: null })
    .mockResolvedValue({ lines: ["done"], running: false, exit_code: 0 });

  await act(async () => root.render(<Parent />));
  const run = [...document.querySelectorAll("button")].find((b) =>
    /run setup/i.test(b.textContent ?? ""),
  );
  expect(run, document.body.textContent ?? "").toBeDefined();
  await act(async () => run!.click());
  for (let i = 0; i < 20; i++) {
    await act(async () => vi.advanceTimersByTimeAsync(500));
  }

  expect(apiMocks.runToolsetPostSetup).toHaveBeenCalledOnce();
  expect(apiMocks.getActionStatus).toHaveBeenCalledTimes(2);
  expect(refreshed).toHaveBeenCalledOnce();
});
