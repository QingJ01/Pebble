import { useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { CheckCircle2, XCircle } from "lucide-react";
import Button from "@/components/ui/Button";
import { useToastStore } from "@/stores/toast.store";
import { extractErrorMessage } from "@/lib/extractErrorMessage";
import { SettingsNotice, SettingsSection } from "@/features/settings/SettingsLayout";
import { useModelConnections } from "@/features/ai/api";
import { ConnectionSelect, ModelInput, pickableConnections } from "@/features/ai/ModelFields";
import ChatGptPlanNote from "@/features/ai/ChatGptPlanNote";
import { useAgentModel, useAgentModelMutations, type AgentModelTest } from "./model-api";
import "./agent.css";

/** Settings → AI & Translation → AI assistant: the model the assistant
 *  talks to, on one of the shared model connections. */
export default function AssistantSettingsTab() {
  const { t } = useTranslation();
  const addToast = useToastStore((s) => s.addToast);
  const { data: saved } = useAgentModel();
  const { data: connectionsView } = useModelConnections();
  const { save, clear, test } = useAgentModelMutations();
  const [connectionId, setConnectionId] = useState("");
  const [model, setModel] = useState("");
  const [result, setResult] = useState<AgentModelTest | null>(null);

  useEffect(() => {
    if (!saved) return;
    setConnectionId(saved.connectionId);
    setModel(saved.model);
  }, [saved]);

  const connections = pickableConnections(connectionsView?.connections, saved?.connectionId);
  const selected = connections.find((connection) => connection.id === connectionId);
  const dirty = !saved || connectionId !== saved.connectionId || model.trim() !== saved.model;
  const canSave = connectionId !== "" && model.trim() !== "";

  function handleSave(event: FormEvent) {
    event.preventDefault();
    save.mutate(
      { connectionId, model },
      {
        onSuccess: () => addToast({ message: t("assistantSettings.saved", "Assistant model saved"), type: "success" }),
        onError: (error) => addToast({ message: extractErrorMessage(error), type: "error" }),
      },
    );
  }

  function handleTest() {
    setResult(null);
    test.mutate(
      { connectionId, model },
      {
        onSuccess: setResult,
        onError: (error) => setResult({ ok: false, latencyMs: 0, message: extractErrorMessage(error) }),
      },
    );
  }

  const isChatgpt = selected?.kind === "chatgpt";
  const local = !!selected?.local;

  return (
    <>
      <SettingsSection
        title={t("assistantSettings.title", "AI assistant")}
        description={t(
          "assistantSettings.modelDescShared",
          "The model Pebble uses to answer your questions. Reminders and briefings work without one.",
        )}
      >
        {connections.length === 0 ? (
          <SettingsNotice tone="info">{t("aiSettings.addConnectionFirst", "Add a model connection above first.")}</SettingsNotice>
        ) : (
          <form className="assistant-form" onSubmit={handleSave}>
            <ConnectionSelect
              id="assistant-connection"
              connections={connections}
              value={connectionId}
              onChange={(id) => {
                setConnectionId(id);
                setResult(null);
              }}
            />
            <ModelInput id="assistant-model" connectionId={connectionId} value={model} onChange={setModel} />
            {isChatgpt && (
              <>
                <ChatGptPlanNote />
                <p className="assistant-hint">
                  {t("assistantSettings.chatgptNoBackground", "Automatic help (notification triage and summaries) doesn't use your ChatGPT plan; it needs another connection.")}
                </p>
              </>
            )}
            <div className="settings-actions">
              <Button type="submit" variant="primary" disabled={!canSave || !dirty} loading={save.isPending}>
                {t("assistantSettings.save", "Save")}
              </Button>
              <Button type="button" onClick={handleTest} disabled={!canSave} loading={test.isPending}>
                {t("assistantSettings.test", "Test connection")}
              </Button>
              {saved?.configured && (
                <Button type="button" variant="danger-ghost" onClick={() => clear.mutate()}>
                  {t("assistantSettings.remove", "Remove")}
                </Button>
              )}
            </div>
            {result && (
              <p className={`assistant-test${result.ok ? " is-ok" : " is-error"}`} role="status">
                {result.ok ? <CheckCircle2 size={14} aria-hidden="true" /> : <XCircle size={14} aria-hidden="true" />}
                {result.ok
                  ? t("assistantSettings.testOk", "Connected · answered in {{ms}} ms", { ms: result.latencyMs })
                  : t("assistantSettings.testFailed", "Couldn't reach the model: {{message}}", { message: result.message })}
              </p>
            )}
          </form>
        )}
      </SettingsSection>

      <SettingsSection title={t("assistantSettings.privacyTitle", "What the model sees")}>
        <SettingsNotice tone={local ? "success" : "neutral"}>
          {local
            ? t("assistantSettings.privacyLocal", "This model runs on your computer: your mail stays on this device.")
            : isChatgpt
              ? t(
                "assistantSettings.privacyChatgpt",
                "When you ask Pebble something, the mail it needs to answer is sent to OpenAI under your ChatGPT plan, and OpenAI doesn't store the request for Pebble. Nothing is sent until you ask, and each answer shows which messages were used.",
              )
              : t(
                "assistantSettings.privacyCloud",
                "When you ask Pebble something, the mail it needs to answer is sent to this service. Nothing is sent until you ask, and each answer shows which messages were used.",
              )}
        </SettingsNotice>
      </SettingsSection>
    </>
  );
}
