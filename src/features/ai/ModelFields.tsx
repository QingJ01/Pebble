import { useId } from "react";
import { useTranslation } from "react-i18next";
import Input from "@/components/ui/Input";
import { useConnectionModels, type ModelConnection } from "./api";

/** The connections a feature may pick: API services, and the ChatGPT plan
 *  once signed in with plan use allowed. */
export function pickableConnections(connections: ModelConnection[] | undefined, current?: string) {
  return (connections ?? []).filter(
    (c) => c.kind === "openai_compatible" || (c.chatgpt?.signedIn && c.chatgpt.planUse) || c.id === current,
  );
}

export function connectionLabel(connection: ModelConnection, t: (key: string, fallback: string) => string) {
  if (connection.kind === "chatgpt") return t("aiSettings.chatgptPlanName", "ChatGPT plan");
  return connection.name;
}

/** Connection picker for one feature. */
export function ConnectionSelect({
  id,
  connections,
  value,
  onChange,
}: {
  id: string;
  connections: ModelConnection[];
  value: string;
  onChange: (id: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="field">
      <label htmlFor={id} className="field__label">{t("aiSettings.connection", "Connection")}</label>
      <select id={id} className="select" value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="">{t("aiSettings.chooseConnection", "Choose a connection")}</option>
        {connections.map((connection) => (
          <option key={connection.id} value={connection.id}>
            {connectionLabel(connection, t)}
          </option>
        ))}
      </select>
    </div>
  );
}

/** Model name, with the connection's models as suggestions when it lists them. */
export function ModelInput({
  id,
  connectionId,
  value,
  onChange,
  placeholder,
}: {
  id: string;
  connectionId: string;
  value: string;
  onChange: (model: string) => void;
  placeholder?: string;
}) {
  const { t } = useTranslation();
  const listId = useId();
  const { data: models = [], isFetching } = useConnectionModels(connectionId || null);
  return (
    <div className="field">
      <label htmlFor={id} className="field__label">{t("aiSettings.model", "Model")}</label>
      <Input
        id={id}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        placeholder={placeholder ?? (isFetching ? t("aiSettings.loadingModels", "Loading models…") : "gpt-4o-mini")}
        list={models.length > 0 ? listId : undefined}
        spellCheck={false}
        autoComplete="off"
      />
      {models.length > 0 && (
        <datalist id={listId}>
          {models.map((model) => (
            <option key={model.id} value={model.id}>{model.label}</option>
          ))}
        </datalist>
      )}
    </div>
  );
}
