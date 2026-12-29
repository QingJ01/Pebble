import { useState, useEffect } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useContactNames } from "@/hooks/useContactNames";
import { getRenderedHtml } from "@/lib/api";
import type { Message, PrivacyMode, RenderedHtml } from "@/lib/api";
import { queryClient } from "@/lib/query-client";
import { defaultPrivacyMode } from "@/lib/privacyMode";
import { sanitizeHtml } from "@/lib/sanitizeHtml";
import { formatDateTime } from "@/lib/formatDate";
import { useMissingBody } from "@/hooks/useMissingBody";
import MissingBody from "./MissingBody";
import { ShadowDomEmail } from "./ShadowDomEmail";
import ContactAddressAction from "./ContactAddressAction";
import MessageParticipants from "./MessageParticipants";
import AttachmentList from "./AttachmentList";
import ResumeDraftButton from "./ResumeDraftButton";
import MoveToButton from "./MoveToButton";
import "./message-reader.css";

function reloadThread() {
  void queryClient.invalidateQueries({ queryKey: ["threadMessages"] });
}

interface Props {
  message: Message;
  defaultExpanded?: boolean;
}

function formatFullDate(timestamp: number, language?: string): string {
  return formatDateTime(timestamp, {
    year: "numeric", month: "short", day: "numeric",
    hour: "2-digit", minute: "2-digit",
  }, language);
}

export default function ThreadMessageBubble({ message, defaultExpanded = false }: Props) {
  const { t, i18n } = useTranslation();
  const { nameOf } = useContactNames();
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [rendered, setRendered] = useState<(RenderedHtml & { privacyMode: PrivacyMode }) | null>(null);
  const senderName = nameOf(message.from_name, message.from_address);
  const contactParticipantsGroups = [
    { label: t("thread.to", "To:"), participants: message.to_list ?? [] },
    { label: t("thread.cc", "Cc:"), participants: message.cc_list ?? [] },
  ];

  const { missing: bodyMissing, error: bodyError, retry: retryBody } = useMissingBody(message, expanded, reloadThread);

  useEffect(() => {
    if (expanded && !rendered && !bodyMissing) {
      const privacyMode = defaultPrivacyMode();
      getRenderedHtml(message.id, privacyMode)
        .then((html) => setRendered({ ...html, html: sanitizeHtml(html.html), privacyMode }))
        .catch((err) => console.warn("Failed to render thread message HTML", err));
    }
  }, [expanded, rendered, bodyMissing, message.id]);

  return (
    <div className="thread-bubble">
      {message.is_draft && !bodyMissing && (
        <div className="thread-bubble__draft">
          <ResumeDraftButton messageId={message.id} />
        </div>
      )}
      {/* Header - always visible (full-width disclosure row) */}
      <button
        type="button"
        className="thread-bubble__header"
        onClick={() => setExpanded(!expanded)}
        aria-expanded={expanded}
      >
        {expanded
          ? <ChevronDown size={14} className="thread-bubble__chevron" aria-hidden="true" />
          : <ChevronRight size={14} className="thread-bubble__chevron" aria-hidden="true" />}
        <span className="thread-bubble__sender">
          {senderName}
        </span>
        <span className="thread-bubble__date">
          {formatFullDate(message.date, i18n?.language)}
        </span>
      </button>

      {/* Body - only when expanded */}
      {expanded && (
        <div className="thread-bubble__body">
          <MoveToButton messages={[message]} showLabel/>
          <div className="reader-sender-card">
            <div className="reader-sender-card__line">
              <span className="reader-sender-card__name">
                {senderName}
              </span>
              {senderName !== message.from_address && (
                <span className="reader-sender-card__address">
                  &lt;{message.from_address}&gt;
                </span>
              )}
              <ContactAddressAction
                accountId={message.account_id}
                name={message.from_name}
                address={message.from_address}
              />
            </div>
            <MessageParticipants accountId={message.account_id} groups={contactParticipantsGroups} />
          </div>
          {bodyMissing ? (
            <MissingBody error={bodyError} onRetry={retryBody} />
          ) : rendered?.html ? (
            <ShadowDomEmail html={rendered.html} privacyMode={rendered.privacyMode} />
          ) : (
            <pre className="reader-plain-text">
              {message.body_text}
            </pre>
          )}
          {message.has_attachments && <AttachmentList messageId={message.id} />}
        </div>
      )}
    </div>
  );
}
