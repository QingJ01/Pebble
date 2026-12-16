import { useTranslation } from "react-i18next";
import Button from "@/components/ui/Button";
import { CHATGPT_USAGE_URL, openExternal } from "./api";

/** "Using ChatGPT plan · Manage usage": shown wherever requests run on the
 *  user's ChatGPT plan (OpenAI's Sign in with ChatGPT guidelines). */
export default function ChatGptPlanNote({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <p className={["chatgpt-plan-note", className].filter(Boolean).join(" ")}>
      <span>{t("aiSettings.usingPlan", "Using ChatGPT plan")}</span>
      <span aria-hidden="true">·</span>
      <Button type="button" variant="link" size="sm" onClick={() => openExternal(CHATGPT_USAGE_URL)}>
        {t("aiSettings.manageUsage", "Manage usage")}
      </Button>
    </p>
  );
}
