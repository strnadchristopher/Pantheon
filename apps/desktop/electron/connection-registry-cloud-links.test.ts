import assert from "node:assert/strict";

import { test } from "vitest";

import { normalizeRegistry, updateEligibility } from "./connection-registry";

test("update fan-out excludes a cloud-linked row saved as a plain remote", () => {
  const registry = normalizeRegistry({
    connections: [
      {
        id: "managed",
        kind: "remote",
        label: "Managed",
        url: "https://gateway.example.invalid",
        cloudAccountId: "account:team",
        cloudMachineId: "machine-1",
      },
    ],
  });
  const managed = registry.connections.find((row) => row.id === "managed")!;

  assert.deepEqual(updateEligibility(managed), {
    eligible: false,
    reason: "cloud-managed",
  });
});
