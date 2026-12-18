import { useId, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { CheckCircle2, Cloud, Laptop, Loader2, XCircle } from "lucide-react";
import Button from "@/components/ui/Button";
import Dialog from "@/components/ui/Dialog";
import Input from "@/components/ui/Input";
import { extractErrorMessage } from "@/lib/extractErrorMessage";
import { SettingsList, SettingsListRow, SettingsNotice, SettingsSection, StatusChip } from "@/features/settings/SettingsLayout";
import ChatGptPlanNote from "./ChatGptPlanNote";
import ChatGptLogo from "./ChatGptLogo";
import {
  CHATGPT_USAGE_URL,
  openExternal,
  useConnectionMutations,
  useModelConnections,
  type ConnectionTest,
  type ModelConnection,
  type RemovedConnection,
} from "./api";
import "./ai.css";

const PRESETS: Array<{ key: string; label: string; endpoint: string }> = [
  { key: "ollama", label: "Ollama", endpoint: "http://localhost:11434" },
  { key: "lmstudio", label: "LM Studio", endpoint: "http://localhost:1234" },
  { key: "openai", label: "OpenAI", endpoint: "https://api.openai.com" },
  { key: "openrouter", label: "OpenRouter", endpoint: "https://openrouter.ai/api/v1" },
  { key: "deepseek", label: "DeepSeek", endpoint: "https://api.deepseek.com" },
];

/** Settings → AI & Translation → Model connections (#156): each AI service
 *  is set up once here, and the assistant and translation choose from them. */
export default function ConnectionsSection() {
  const { t } = useTranslation();
  const { data } = useModelConnections();
  const mutations = useConnectionMutations();
  const [editing, setEditing] = useState<ModelConnection | "new" | null>(null);
  const [removing, setRemoving] = useState<ModelConnection | null>(null);
  const [tests, setTests] = useState<Record<string, ConnectionTest>>({});
  const [revocationUnconfirmed, setRevocationUnconfirmed] = useState(false);
  const connections = data?.connections ?? [];
  const services = connections.filter((connection) => connection.kind === "openai_compatible");
  const chatgpt = connections.find((connection) => connection.kind === "chatgpt");
  const chatgptReady = !!chatgpt?.chatgpt?.signedIn && !!chatgpt.chatgpt.planUse;

  function row(connection: ModelConnection) {
    return (
      <ConnectionRow
        key={connection.id}
        connection={connection}
        test={tests[connection.id]}
        testing={mutations.test.isPending && mutations.test.variables?.id === connection.id}
        onTest={() => runTest(connection)}
        onEdit={() => setEditing(connection)}
        onRemove={() => setRemoving(connection)}
      />
    );
  }

  function runTest(connection: ModelConnection) {
    setTests((current) => {
      const { [connection.id]: _, ...rest } = current;
      return rest;
    });
    mutations.test.mutate(
      { id: connection.id },
      {
        onSuccess: (result) => setTests((current) => ({ ...current, [connection.id]: result })),
        onError: (error) =>
          setTests((current) => ({ ...current, [connection.id]: { ok: false, latencyMs: 0, message: extractErrorMessage(error) } })),
      },
    );
  }

  return (
    <SettingsSection
      title={t("aiSettings.connectionsTitle", "Model connections")}
      description={t(
        "aiSettings.connectionsDesc",
        "Set up each AI service once. The assistant and translation each choose a model from these connections, the same one or different ones.",
      )}
    >
      {revocationUnconfirmed && (
        <SettingsNotice tone="warning" role="alert" className="ai-revocation-notice">
          <p>
            {t(
              "aiSettings.revokeUnconfirmed",
              "Pebble signed out of ChatGPT on this computer, but OpenAI didn't confirm that Pebble's access was revoked. To be sure, disconnect Pebble in your ChatGPT settings.",
            )}
          </p>
          <div className="settings-actions">
            <Button type="button" size="sm" onClick={() => openExternal(CHATGPT_USAGE_URL)}>
              {t("aiSettings.openChatgptSettings", "Open ChatGPT settings")}
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={() => setRevocationUnconfirmed(false)}>
              {t("aiSettings.gotIt", "Got it")}
            </Button>
          </div>
        </SettingsNotice>
      )}

      <SettingsList aria-label={t("aiSettings.connectionsTitle", "Model connections")}>
        {services.map(row)}
        {chatgpt && chatgptReady
          ? row(chatgpt)
          : <ChatGptSignInRow connection={chatgpt} onRemove={() => chatgpt && setRemoving(chatgpt)} />}
      </SettingsList>

      {editing ? (
        <ConnectionForm
          key={editing === "new" ? "new" : editing.id}
          connection={editing === "new" ? null : editing}
          onDone={() => setEditing(null)}
        />
      ) : (
        <div className="settings-actions">
          <Button type="button" onClick={() => setEditing("new")}>
            {t("aiSettings.addService", "Add an API service")}
          </Button>
        </div>
      )}

      <RemoveDialog
        connection={removing}
        onClose={() => setRemoving(null)}
        onRemoved={(result) => setRevocationUnconfirmed(result?.revocationConfirmed === false)}
      />
      <WelcomeDialog open={!!data?.chatgptWelcomePending} onClose={() => mutations.ackWelcome.mutate()} />
    </SettingsSection>
  );
}

function UsedBy({ connection }: { connection: ModelConnection }) {
  const { t } = useTranslation();
  if (connection.usedBy.length === 0) return null;
  return (
    <span className="ai-connection__uses">
      {connection.usedBy.includes("assistant") && <StatusChip tone="info">{t("aiSettings.usedByAssistant", "Assistant")}</StatusChip>}
      {connection.usedBy.includes("translate") && <StatusChip tone="info">{t("aiSettings.usedByTranslate", "Translation")}</StatusChip>}
    </span>
  );
}

function ConnectionRow({
  connection,
  test,
  testing,
  onTest,
  onEdit,
  onRemove,
}: {
  connection: ModelConnection;
  test?: ConnectionTest;
  testing: boolean;
  onTest: () => void;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const account = connection.chatgpt;
  const isChatgpt = connection.kind === "chatgpt";
  const signedIn = !!account?.signedIn;
  const meta = isChatgpt ? (
    <>
      <span>
        {signedIn
          ? t("aiSettings.chatgptAccount", "ChatGPT plan · {{email}}", { email: account?.email || "?" })
          : t("aiSettings.chatgptSignedOut", "Signed out")}
      </span>
      <UsedBy connection={connection} />
    </>
  ) : (
    <>
      <span className="ai-connection__endpoint">{connection.endpoint}</span>
      {connection.local && <StatusChip tone="success">{t("aiSettings.local", "On this computer")}</StatusChip>}
      <UsedBy connection={connection} />
    </>
  );
  const Icon = connection.local ? Laptop : Cloud;
  return (
    <SettingsListRow
      className="ai-connection"
      leading={
        <span className="ai-connection__icon" aria-hidden="true">
          {isChatgpt ? <ChatGptLogo size={15} /> : <Icon size={15} />}
        </span>
      }
      title={isChatgpt ? "ChatGPT" : connection.name}
      meta={meta}
      actions={
        <>
          {(!isChatgpt || (signedIn && account?.planUse)) && (
            <Button size="sm" onClick={onTest} loading={testing}>{t("aiSettings.test", "Test")}</Button>
          )}
          {!isChatgpt && <Button size="sm" onClick={onEdit}>{t("aiSettings.edit", "Edit")}</Button>}
          <Button size="sm" variant="danger-ghost" onClick={onRemove}>
            {isChatgpt && signedIn ? t("aiSettings.disconnect", "Disconnect") : t("aiSettings.remove", "Remove")}
          </Button>
        </>
      }
    >
      {isChatgpt && signedIn && account?.planUse && <ChatGptPlanNote />}
      {test && (
        <p className={`ai-result${test.ok ? " is-ok" : " is-error"}`} role="status">
          {test.ok ? <CheckCircle2 size={14} aria-hidden="true" /> : <XCircle size={14} aria-hidden="true" />}
          {test.ok
            ? t("aiSettings.testOk", "Connected · {{ms}} ms", { ms: test.latencyMs })
            : t("aiSettings.testFailed", "Couldn't connect: {{message}}", { message: test.message })}
        </p>
      )}
    </SettingsListRow>
  );
}

/** The ChatGPT row before sign-in: "Continue with ChatGPT" signs in in the
 *  browser to use the ChatGPT plan (#155). */
function ChatGptSignInRow({ connection, onRemove }: { connection?: ModelConnection; onRemove: () => void }) {
  const { t } = useTranslation();
  const { signIn, cancelSignIn } = useConnectionMutations();
  const [error, setError] = useState<string | null>(null);
  const account = connection?.chatgpt;
  const needsPlanUse = !!account?.signedIn && !account.planUse;
  const waiting = signIn.isPending;

  function start(newAccount: boolean) {
    setError(null);
    signIn.mutate(newAccount, { onError: (err) => setError(extractErrorMessage(err)) });
  }

  return (
    <SettingsListRow
      className="ai-connection"
      leading={
        <span className="ai-connection__icon" aria-hidden="true">
          <ChatGptLogo size={15} />
        </span>
      }
      title="ChatGPT"
      meta={
        waiting ? (
          <span className="ai-connection__waiting" role="status">
            <Loader2 size={12} className="ai-spin" aria-hidden="true" />
            {t("aiSettings.chatgptWaiting", "Finish signing in in your browser…")}
          </span>
        ) : needsPlanUse ? (
          t("aiSettings.chatgptNeedsPlanUse", "You're signed in, but Pebble isn't allowed to use your plan. Sign in again and allow it.")
        ) : (
          t("aiSettings.chatgptRowDesc", "Use your Plus or Pro plan instead of an API key. Only used for what you ask.")
        )
      }
      actions={
        waiting ? (
          <Button size="sm" onClick={() => cancelSignIn.mutate()}>{t("common.cancel", "Cancel")}</Button>
        ) : (
          <>
            <Button size="sm" onClick={() => start(false)}>
              {t("aiSettings.continueWithChatgpt", "Continue with ChatGPT")}
            </Button>
            {connection && (
              <Button size="sm" variant="danger-ghost" onClick={onRemove}>{t("aiSettings.remove", "Remove")}</Button>
            )}
          </>
        )
      }
    >
      {error && (
        <p className="ai-result is-error" role="alert">
          <XCircle size={14} aria-hidden="true" />
          <span>
            {error}
            {error.includes("different ChatGPT account") && (
              <>
                {" "}
                <Button type="button" variant="link" size="sm" onClick={() => start(true)}>
                  {t("aiSettings.useAnotherAccount", "Use another account")}
                </Button>
              </>
            )}
          </span>
        </p>
      )}
    </SettingsListRow>
  );
}

/** Add or change an OpenAI-compatible service. */
function ConnectionForm({ connection, onDone }: { connection: ModelConnection | null; onDone: () => void }) {
  const { t } = useTranslation();
  const formId = useId();
  const { save, test } = useConnectionMutations();
  const [name, setName] = useState(connection?.name ?? "");
  const [endpoint, setEndpoint] = useState(connection?.endpoint ?? "");
  const [apiKey, setApiKey] = useState("");
  const [result, setResult] = useState<ConnectionTest | null>(null);
  const [error, setError] = useState<string | null>(null);
  const canSave = endpoint.trim() !== "";

  function handleSave(event: FormEvent) {
    event.preventDefault();
    setError(null);
    save.mutate(
      { id: connection?.id, name, endpoint, apiKey: apiKey || undefined },
      { onSuccess: onDone, onError: (err) => setError(extractErrorMessage(err)) },
    );
  }

  function handleTest() {
    setResult(null);
    test.mutate(
      { id: connection?.id, endpoint, apiKey: apiKey || undefined },
      {
        onSuccess: setResult,
        onError: (err) => setResult({ ok: false, latencyMs: 0, message: extractErrorMessage(err) }),
      },
    );
  }

  return (
    <form className="assistant-form ai-connection-form" onSubmit={handleSave} aria-label={t("aiSettings.serviceForm", "AI service")}>
      <div className="assistant-presets" role="group" aria-label={t("assistantSettings.presets", "Presets")}>
        {PRESETS.map((preset) => (
          <button
            key={preset.key}
            type="button"
            className="agent-chip"
            onClick={() => {
              setEndpoint(preset.endpoint);
              if (!name.trim() || PRESETS.some((p) => p.label === name)) setName(preset.label);
              setResult(null);
            }}
          >
            {preset.label}
          </button>
        ))}
      </div>
      <label className="field" htmlFor={`${formId}-name`}>
        <span className="field__label">{t("aiSettings.name", "Name")}</span>
        <Input id={`${formId}-name`} value={name} onChange={(e) => setName(e.target.value)} placeholder={t("aiSettings.namePlaceholder", "Shown when choosing a connection")} />
      </label>
      <label className="field" htmlFor={`${formId}-endpoint`}>
        <span className="field__label">{t("assistantSettings.endpoint", "Endpoint")}</span>
        <Input id={`${formId}-endpoint`} value={endpoint} onChange={(e) => setEndpoint(e.target.value)} placeholder="https://api.openai.com" spellCheck={false} />
      </label>
      <label className="field" htmlFor={`${formId}-key`}>
        <span className="field__label">{t("assistantSettings.apiKey", "API key")}</span>
        <Input
          id={`${formId}-key`}
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={connection?.hasApiKey
            ? t("assistantSettings.apiKeySaved", "Saved — leave empty to keep it")
            : t("assistantSettings.apiKeyOptional", "Not needed for local models")}
          autoComplete="off"
        />
      </label>
      <div className="settings-actions">
        <Button type="submit" variant="primary" disabled={!canSave} loading={save.isPending}>
          {t("assistantSettings.save", "Save")}
        </Button>
        <Button type="button" onClick={handleTest} disabled={!canSave} loading={test.isPending}>
          {t("assistantSettings.test", "Test connection")}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>{t("common.cancel", "Cancel")}</Button>
      </div>
      {result && (
        <p className={`ai-result${result.ok ? " is-ok" : " is-error"}`} role="status">
          {result.ok ? <CheckCircle2 size={14} aria-hidden="true" /> : <XCircle size={14} aria-hidden="true" />}
          {result.ok
            ? t("aiSettings.testOk", "Connected · {{ms}} ms", { ms: result.latencyMs })
            : t("aiSettings.testFailed", "Couldn't connect: {{message}}", { message: result.message })}
        </p>
      )}
      {error && <SettingsNotice tone="danger" role="alert">{error}</SettingsNotice>}
    </form>
  );
}

/** Confirm removing a connection, naming the features that stop using it. */
function RemoveDialog({
  connection,
  onClose,
  onRemoved,
}: {
  connection: ModelConnection | null;
  onClose: () => void;
  onRemoved: (result: RemovedConnection | null | undefined) => void;
}) {
  const { t } = useTranslation();
  const titleId = useId();
  const { remove } = useConnectionMutations();
  const [error, setError] = useState<string | null>(null);
  const isChatgpt = connection?.kind === "chatgpt";
  const uses = connection?.usedBy ?? [];
  const affected = [
    uses.includes("assistant") ? t("aiSettings.usedByAssistant", "Assistant") : null,
    uses.includes("translate") ? t("aiSettings.usedByTranslate", "Translation") : null,
  ].filter(Boolean).join(t("aiSettings.listJoin", ", "));

  return (
    <Dialog open={!!connection} onClose={onClose} labelledBy={titleId} role="alertdialog" busy={remove.isPending}>
      <h2 id={titleId} className="dialog-title">
        {isChatgpt
          ? t("aiSettings.disconnectTitle", "Disconnect ChatGPT?")
          : t("aiSettings.removeTitle", "Remove {{name}}?", { name: connection?.name ?? "" })}
      </h2>
      <p className="dialog-message">
        {affected
          ? t("aiSettings.removeAffects", "{{features}} use this connection and will stop until you choose another one. Pebble won't switch to another service by itself.", { features: affected })
          : t("aiSettings.removeUnused", "Nothing uses this connection.")}
      </p>
      {isChatgpt && (
        <p className="dialog-message">
          {t("aiSettings.disconnectSignOut", "Pebble signs out on this computer and asks OpenAI to revoke its access. If OpenAI doesn't confirm it, Pebble tells you.")}
        </p>
      )}
      {error && <SettingsNotice tone="danger" role="alert">{error}</SettingsNotice>}
      <div className="dialog-actions">
        <Button type="button" onClick={onClose}>{t("common.cancel", "Cancel")}</Button>
        <Button
          type="button"
          variant="danger"
          loading={remove.isPending}
          onClick={() => {
            if (!connection) return;
            setError(null);
            remove.mutate(connection.id, {
              onSuccess: (result) => {
                onRemoved(result);
                onClose();
              },
              onError: (err) => setError(extractErrorMessage(err)),
            });
          }}
        >
          {isChatgpt ? t("aiSettings.disconnect", "Disconnect") : t("aiSettings.remove", "Remove")}
        </Button>
      </div>
    </Dialog>
  );
}

/** The one-time notice after the first sign-in with plan use. */
function WelcomeDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation();
  const titleId = useId();
  return (
    <Dialog open={open} onClose={onClose} labelledBy={titleId}>
      <h2 id={titleId} className="dialog-title">{t("aiSettings.welcomeTitle", "You're using your ChatGPT plan")}</h2>
      <p className="dialog-message">
        {t(
          "aiSettings.welcomeBody",
          "Questions you ask the assistant and translations you ask for count toward your ChatGPT plan's usage limits. Pebble never uses your plan for automatic work. You can see your usage and set limits in ChatGPT.",
        )}
      </p>
      <div className="dialog-actions">
        <Button type="button" variant="link" onClick={() => openExternal(CHATGPT_USAGE_URL)}>
          {t("aiSettings.manageUsage", "Manage usage")}
        </Button>
        <Button type="button" variant="primary" onClick={onClose}>{t("aiSettings.gotIt", "Got it")}</Button>
      </div>
    </Dialog>
  );
}
