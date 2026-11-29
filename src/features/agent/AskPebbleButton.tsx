import { useTranslation } from "react-i18next";
import { Sparkles } from "lucide-react";
import IconButton from "@/components/ui/IconButton";
import { useAccountsQuery } from "@/hooks/queries";
import { useUIStore } from "@/stores/ui.store";
import { useAskContext } from "./askContext";

/** Reader toolbar: ask the assistant about the message being read. */
export default function AskPebbleButton({
  accountId,
  messageId,
  subject,
  from,
}: {
  accountId: string;
  messageId: string;
  subject: string;
  from: string;
}) {
  const { t } = useTranslation();
  const setActiveView = useUIStore((s) => s.setActiveView);
  const setContext = useAskContext((s) => s.setContext);
  const { data: accounts, isSuccess } = useAccountsQuery();
  // The assistant doesn't read Gmail yet (#107): until the accounts are
  // known, it can't tell, so the button waits.
  const account = isSuccess ? accounts?.find((candidate) => candidate.id === accountId) : undefined;
  if (!account || account.provider === "gmail") return null;
  return (
    <IconButton
      size="md"
      label={t("agent.askAboutThis", "Ask Pebble about this")}
      icon={<Sparkles size={16} />}
      onClick={() => {
        setContext({ accountId, messageId, subject, from });
        setActiveView("agent");
      }}
    />
  );
}
