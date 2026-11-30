import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import { ConnectionForm, newProfile } from "./ConnectionForm";
import * as api from "../api/tauri";

vi.mock("../api/tauri", () => ({ testConnection: vi.fn() }));
beforeEach(() => vi.resetAllMocks());

it("passes an explicitly selected 1Password SSH agent to the connection test", async () => {
  const test = vi.mocked(api.testConnection);
  test.mockResolvedValueOnce({ latencyMs: 5, serverVersion: "17" });
  const initial = newProfile();
  if (initial.transport !== "network") throw new Error("Expected a network profile");
  initial.ssh = { host: "bastion.example.com", port: 22, user: "deploy", auth: { method: "agent" } };
  const user = userEvent.setup();
  render(<ConnectionForm initial={initial} onSaved={vi.fn()} onDeleted={vi.fn()} />);

  const auth = screen.getByLabelText("SSH authentication");
  await user.selectOptions(auth, "onePassword");
  await user.click(screen.getByRole("button", { name: "Test connection" }));
  await screen.findByText(/Test passed/);
  expect(test).toHaveBeenCalledWith(expect.objectContaining({
    ssh: { ...initial.ssh, auth: { method: "agent", provider: "onePassword" } },
  }), "");
});

it("passes the SSH configuration to the test and retries with the confirmed fingerprint", async () => {
  const test = vi.mocked(api.testConnection);
  test.mockRejectedValueOnce({ kind: "sshHostUnknown", message: "Unknown SSH host key", algorithm: "ssh-ed25519", fingerprint: "SHA256:example" });
  test.mockResolvedValueOnce({ latencyMs: 5, serverVersion: "17" });
  const user = userEvent.setup();
  render(<ConnectionForm initial={newProfile()} onSaved={vi.fn()} onDeleted={vi.fn()} />);
  await user.click(screen.getByText("SSH tunnel"));
  await user.click(screen.getByLabelText("Use SSH tunnel"));
  await user.type(screen.getByLabelText("SSH host"), "bastion.example.com");
  await user.type(screen.getByLabelText("SSH username"), "deploy");
  await user.click(screen.getByRole("button", { name: "Test connection" }));
  expect(await screen.findByText(/SHA256:example/)).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "Trust and retry" }));
  expect(await screen.findByText(/Test passed/)).toBeTruthy();
  expect(test).toHaveBeenLastCalledWith(expect.objectContaining({
    ssh: { host: "bastion.example.com", port: 22, user: "deploy", auth: { method: "agent" } },
  }), "", { approvedFingerprint: "SHA256:example" });
});

it("requires the verified replacement fingerprint and can remember the key passphrase on a saved profile", async () => {
  const test = vi.mocked(api.testConnection);
  test.mockRejectedValueOnce({ kind: "sshHostChanged", message: "The SSH host key changed.", algorithm: "ssh-ed25519",
    previousFingerprint: "SHA256:old", fingerprint: "SHA256:new" });
  test.mockRejectedValueOnce({ kind: "sshPassphrase", message: "Enter the passphrase for this SSH private key." });
  test.mockResolvedValueOnce({ latencyMs: 5, serverVersion: "17" });
  const user = userEvent.setup();
  const initial = newProfile();
  if (initial.transport !== "network") throw new Error("Expected a network profile");
  initial.id = "saved";
  initial.ssh = { host: "bastion.example.com", port: 22, user: "deploy", auth: { method: "keyFile", privateKeyPath: "/tmp/key" } };
  render(<ConnectionForm initial={initial} onSaved={vi.fn()} onDeleted={vi.fn()} />);

  await user.click(screen.getByRole("button", { name: "Test connection" }));
  const replace = await screen.findByRole("button", { name: "Replace key and retry" });
  expect((replace as HTMLButtonElement).disabled).toBe(true);
  await user.type(screen.getByLabelText("Fingerprint verified with your administrator"), "SHA256:new");
  await user.click(replace);
  await user.type(await screen.findByLabelText("Private key passphrase"), "key-passphrase");
  await user.click(screen.getByLabelText("Remember in Keychain"));
  await user.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText(/Test passed/)).toBeTruthy();
  expect(test).toHaveBeenLastCalledWith(initial, undefined, { approvedFingerprint: "SHA256:new", replacingFingerprint: "SHA256:old",
    passphrase: "key-passphrase", rememberPassphrase: true });
  expect(initial.ssh).not.toHaveProperty("passphrase");
});
