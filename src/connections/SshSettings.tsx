import { isMac } from "../platform";
import { useState } from "react";
import type { SshAttempt, SshConfig } from "../api/types";
import { Button } from "../components/Button";

type SshChallenge = { kind: "sshPassphrase"; message: string } | {
  kind: "sshHostUnknown" | "sshHostChanged";
  message: string;
  algorithm: string;
  fingerprint: string;
  previousFingerprint?: string;
};

export function sshChallenge(error: unknown): SshChallenge | null {
  const value = error as SshChallenge | null;
  switch (value?.kind) {
    case "sshPassphrase":
    case "sshHostUnknown":
    case "sshHostChanged":
      return value;
    default:
      return null;
  }
}

interface SettingsProps {
  ssh?: SshConfig;
  onChange: (ssh: SshConfig | undefined) => void;
  chooseKey: () => void;
  forget?: () => void;
  busy: boolean;
}

export function SshSettings({ ssh, onChange, chooseKey, forget, busy }: SettingsProps) {
  const [open, setOpen] = useState(!!ssh);
  const mac = isMac();
  const authChoice = ssh?.auth.method === "agent" ? ssh.auth.provider ?? "agent" : ssh?.auth.method;
  return (
    <details open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>SSH tunnel <span className="conn-summary-value">{ssh ? "On" : "Off"}</span></summary>
      <div className="conn-details-body">
        <label className="conn-check">
          <input type="checkbox" checked={!!ssh} disabled={busy} onChange={(e) => onChange(e.target.checked
            ? { host: "", port: 22, user: "", auth: { method: "agent" } }
            : undefined)} />
          Use SSH tunnel
        </label>
        {ssh && <>
          <label>SSH host<input value={ssh.host} onChange={(e) => onChange({ ...ssh, host: e.target.value })} /></label>
          <label>SSH port<input type="number" min="1" max="65535" value={Number.isNaN(ssh.port) ? "" : ssh.port}
            onChange={(e) => onChange({ ...ssh, port: e.target.valueAsNumber })} /></label>
          <label>SSH username<input value={ssh.user} onChange={(e) => onChange({ ...ssh, user: e.target.value })} /></label>
          <label>SSH authentication<select value={authChoice} onChange={(e) => {
            const choice = e.target.value;
            const auth: SshConfig["auth"] = choice === "keyFile"
              ? { method: "keyFile", privateKeyPath: "" }
              : { method: "agent", ...(choice === "onePassword" && { provider: "onePassword" }) };
            onChange({ ...ssh, auth });
          }}>
            <option value="agent">SSH agent</option>
            {(mac || authChoice === "onePassword") && (
              <option value="onePassword" disabled={!mac}>1Password SSH agent</option>
            )}
            <option value="keyFile">Private key file</option>
          </select></label>
          {ssh.auth.method === "keyFile" && <>
            <label>Private key file<input value={ssh.auth.privateKeyPath} onChange={(e) => onChange({
              ...ssh, auth: { method: "keyFile", privateKeyPath: e.target.value },
            })} /></label>
            <div className="conn-ssh-actions">
              <Button variant="secondary" label="Choose key…" onClick={chooseKey} disabled={busy} />
              {forget && <Button variant="ghost" label="Forget saved passphrase" onClick={forget} disabled={busy} />}
            </div>
          </>}
        </>}
      </div>
    </details>
  );
}

interface PromptProps {
  challenge: SshChallenge;
  canRemember: boolean;
  onRetry: (attempt: SshAttempt) => void;
  onCancel: () => void;
}

export function SshPrompt({ challenge, canRemember, onRetry, onCancel }: PromptProps) {
  const [input, setInput] = useState("");
  const [remember, setRemember] = useState(false);
  const passphrase = challenge.kind === "sshPassphrase";
  const rotate = challenge.kind === "sshHostChanged";
  const approved = challenge.kind !== "sshPassphrase" && input.trim() === challenge.fingerprint;
  return (
    <section className="conn-ssh-prompt" aria-label={passphrase ? "SSH key passphrase" : "SSH host verification"}>
      <p role="alert">{challenge.message}</p>
      {!passphrase && <>
        <code>{challenge.algorithm} {challenge.fingerprint}</code>
        {rotate && <p>Previously trusted fingerprint <code>{challenge.previousFingerprint}</code></p>}
      </>}
      {rotate && <label>
        Fingerprint verified with your administrator
        <input autoFocus value={input} onChange={(e) => setInput(e.target.value)} />
      </label>}
      {passphrase && <>
        <label>Private key passphrase<input autoFocus type="password" autoComplete="off" value={input}
          onChange={(e) => setInput(e.target.value)} /></label>
        {canRemember && <label className="conn-check">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          {isMac() ? "Remember in Keychain" : "Remember passphrase"}
        </label>}
      </>}
      <div className="conn-ssh-actions">
        <Button variant="secondary" label="Cancel" onClick={onCancel} />
        <Button variant="primary" label={passphrase ? "Retry" : rotate ? "Replace key and retry" : "Trust and retry"}
          disabled={passphrase ? !input : rotate && !approved}
          onClick={() => onRetry(challenge.kind === "sshPassphrase" ? { passphrase: input, rememberPassphrase: remember } : {
            approvedFingerprint: challenge.fingerprint,
            ...(rotate && { replacingFingerprint: challenge.previousFingerprint }),
          })} />
      </div>
    </section>
  );
}
