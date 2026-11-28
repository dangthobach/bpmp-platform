import { useCallback, useEffect, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import { Box, Button, Chip, ErrorPanel, Paper, Stack, StatusPanel, Typography } from "@ods/shared-ui";

interface InboxMessage {
  id: string;
  title?: string;
  subject?: string;
  body?: string;
  read?: boolean;
  created_at?: string;
}

interface PreferenceRecord {
  email_enabled?: boolean;
  in_app_enabled?: boolean;
  sms_enabled?: boolean;
}

export function InboxPreferencesWorkspace({ platform }: { platform: PlatformServices }): ReactNode {
  const [messages, setMessages] = useState<InboxMessage[]>([]);
  const [prefs, setPrefs] = useState<PreferenceRecord>({ email_enabled: true, in_app_enabled: true, sms_enabled: false });
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const refresh = useCallback(async () => {
    const [inboxRes, prefRes] = await Promise.all([
      platform.callApi<{ items?: InboxMessage[]; messages?: InboxMessage[] }>({ method: "GET", path: "/v1/notifications/inbox?limit=25" }),
      platform.callApi<{ preferences?: PreferenceRecord }>({ method: "GET", path: "/v1/notifications/preferences" }),
    ]);
    if (!inboxRes.ok) {
      setError(inboxRes.problem.detail || inboxRes.problem.title);
      return;
    }
    setMessages(inboxRes.data.items ?? inboxRes.data.messages ?? []);
    if (prefRes.ok && prefRes.data.preferences) {
      setPrefs(prefRes.data.preferences);
    }
    setError("");
  }, [platform]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleMarkRead = async (msgId: string) => {
    const res = await platform.callApi({
      method: "POST",
      path: "/v1/notifications/inbox/read",
      idempotencyKey: `inbox-read-${msgId}`,
      body: { message_ids: [msgId] },
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setNotice(`Marked notification ${msgId} as read.`);
    await refresh();
  };

  const handleTogglePreference = async (field: keyof PreferenceRecord) => {
    const updated = { ...prefs, [field]: !prefs[field] };
    const res = await platform.callApi({
      method: "PUT",
      path: "/v1/notifications/preferences",
      idempotencyKey: `pref-${field}-${String(updated[field])}`,
      body: updated,
    });
    if (!res.ok) {
      setError(res.problem.detail || res.problem.title);
      return;
    }
    setPrefs(updated);
    setNotice(`Notification preference ${field} updated.`);
  };

  return (
    <Stack spacing={2.5}>
      {error ? <ErrorPanel title="Inbox / preferences error" detail={error} onRetry={() => void refresh()} /> : null}
      {notice ? <StatusPanel title="Updated" detail={notice} /> : null}

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>User Notification Inbox ({messages.length})</Typography>
        <Stack spacing={1}>
          {messages.length === 0 ? (
            <Typography color="text.secondary">Inbox is empty.</Typography>
          ) : messages.map((m) => (
            <Box key={m.id} sx={{ p: 1.5, border: "1px solid #e2e7e3", borderRadius: 1.5, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <Box>
                <Typography fontWeight={700}>{m.title ?? m.subject ?? m.id}</Typography>
                {m.body ? <Typography variant="caption" color="text.secondary">{m.body}</Typography> : null}
              </Box>
              <Stack direction="row" spacing={1} alignItems="center">
                <Chip size="small" label={m.read ? "READ" : "UNREAD"} color={m.read ? "default" : "primary"} />
                {!m.read ? (
                  <Button size="small" variant="outlined" onClick={() => void handleMarkRead(m.id)}>Mark Read</Button>
                ) : null}
              </Stack>
            </Box>
          ))}
        </Stack>
      </Paper>

      <Paper variant="outlined" sx={{ p: 2.5 }}>
        <Typography variant="h6" sx={{ mb: 1.5 }}>Delivery Channel Preferences</Typography>
        <Stack direction="row" spacing={1.5}>
          <Button variant={prefs.email_enabled ? "contained" : "outlined"} onClick={() => void handleTogglePreference("email_enabled")}>
            Email: {prefs.email_enabled ? "ON" : "OFF"}
          </Button>
          <Button variant={prefs.in_app_enabled ? "contained" : "outlined"} onClick={() => void handleTogglePreference("in_app_enabled")}>
            In-App: {prefs.in_app_enabled ? "ON" : "OFF"}
          </Button>
          <Button variant={prefs.sms_enabled ? "contained" : "outlined"} onClick={() => void handleTogglePreference("sms_enabled")}>
            SMS: {prefs.sms_enabled ? "ON" : "OFF"}
          </Button>
        </Stack>
      </Paper>
    </Stack>
  );
}
