import { useEffect, useMemo, useState, type ReactNode } from "react";
import type { PlatformServices } from "@ods/mfe-contract";
import {
  Alert,
  Box,
  Button,
  Chip,
  Divider,
  FormControl,
  InputLabel,
  LoadingPanel,
  MenuItem,
  Paper,
  Select,
  Stack,
  TextField,
  Typography,
} from "@ods/shared-ui";
import type { IntakeOffering } from "./ServiceIntakeCatalog";

interface JsonSchemaProperty {
  type?: string;
  title?: string;
  description?: string;
  enum?: Array<string | number>;
  format?: string;
  default?: unknown;
  maxLength?: number;
}

interface ParsedJsonSchema {
  title?: string | undefined;
  description?: string | undefined;
  properties: Record<string, JsonSchemaProperty>;
  required: string[];
}

interface AuthoringFormRecord {
  id?: string;
  key?: string;
  form_key?: string;
  name?: string;
  schema_json?: unknown;
  latest_version?: { schema_json?: unknown };
}

interface NormalizedDocumentRequirement {
  id: string;
  label: string;
  required: boolean;
}

interface AttachedDocumentRecord {
  documentId: string;
  uploadSessionId: string;
  fileName: string;
  mimeType: string;
  sizeBytes: number;
  sha256: string;
  status: string;
}

interface UploadSessionResponse {
  upload_session: {
    id: string;
    version: number;
    signed_upload_url?: string;
    status: string;
  };
  duplicate?: boolean;
}

interface FinalizeUploadResponse {
  document: {
    id: string;
    status: string;
    file_name: string;
    mime_type: string;
    size_bytes: number;
  };
  duplicate?: boolean;
}

const MAX_UPLOAD_BYTES = 50 * 1024 * 1024;

async function computeFileSha256Hex(file: File): Promise<string> {
  const buffer = await file.arrayBuffer();
  const digest = await crypto.subtle.digest("SHA-256", buffer);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

interface BuiltinCreateBody {
  project_id?: string;
  customer_ref: string;
  branch_ref?: string;
  offering_version_id: string;
  workflow_type: string;
  workflow_version: string;
  intake_payload: Record<string, unknown>;
}

interface BuiltinCreateIntent {
  body: BuiltinCreateBody;
  key: string;
  commandId: string;
}

interface CreateCaseResponse {
  case: {
    id: string;
  };
  duplicate: boolean;
}

function parseSchemaJson(raw: unknown): ParsedJsonSchema | null {
  if (!raw) return null;
  let obj: unknown = raw;
  if (typeof raw === "string") {
    try {
      obj = JSON.parse(raw);
    } catch {
      return null;
    }
  }
  if (!obj || typeof obj !== "object" || Array.isArray(obj)) return null;
  const record = obj as Record<string, unknown>;
  const propsRaw = record.properties;
  const properties: Record<string, JsonSchemaProperty> =
    propsRaw && typeof propsRaw === "object" && !Array.isArray(propsRaw)
      ? (propsRaw as Record<string, JsonSchemaProperty>)
      : {};
  const required = Array.isArray(record.required)
    ? record.required.filter((r): r is string => typeof r === "string")
    : [];
  return {
    title: typeof record.title === "string" ? record.title : undefined,
    description: typeof record.description === "string" ? record.description : undefined,
    properties,
    required,
  };
}

function normalizeDocuments(raw: unknown[] | undefined): NormalizedDocumentRequirement[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .map((entry, idx): NormalizedDocumentRequirement | null => {
      if (typeof entry === "string" && entry.trim()) {
        return { id: `doc-${idx}`, label: entry.trim(), required: true };
      }
      if (entry && typeof entry === "object" && !Array.isArray(entry)) {
        const rec = entry as Record<string, unknown>;
        const label = String(rec.name ?? rec.label ?? rec.title ?? rec.code ?? "").trim();
        if (!label) return null;
        return {
          id: String(rec.code ?? rec.id ?? `doc-${idx}`),
          label,
          required: rec.required === undefined ? true : Boolean(rec.required),
        };
      }
      return null;
    })
    .filter((item): item is NormalizedDocumentRequirement => item !== null);
}

export function BuiltinIntakeWorkspace({
  platform,
  offering,
  onBack,
  onCreated,
}: {
  platform: PlatformServices;
  offering: IntakeOffering;
  onBack(): void;
  onCreated(caseId: string): void;
}): ReactNode {
  const version = offering.active_version;
  const intakeFormKey = version?.intake_form_key?.trim() ?? "";

  const [intakeDraftId] = useState(() => crypto.randomUUID());
  const [customerRef, setCustomerRef] = useState("");
  const [branchRef, setBranchRef] = useState("");
  const [freeformNote, setFreeformNote] = useState("");
  const [formLoading, setFormLoading] = useState(Boolean(intakeFormKey));
  const [formLoadError, setFormLoadError] = useState("");
  const [schema, setSchema] = useState<ParsedJsonSchema | null>(null);
  const [fieldValues, setFieldValues] = useState<Record<string, string>>({});
  const [checkedDocs, setCheckedDocs] = useState<Record<string, boolean>>({});
  const [attachedDocs, setAttachedDocs] = useState<Record<string, AttachedDocumentRecord>>({});
  const [uploadingDocId, setUploadingDocId] = useState("");
  const [docUploadErrors, setDocUploadErrors] = useState<Record<string, string>>({});
  const [submitError, setSubmitError] = useState("");
  const [busy, setBusy] = useState(false);
  const [intent, setIntent] = useState<BuiltinCreateIntent | null>(null);

  const documents = useMemo(
    () => normalizeDocuments(version?.document_requirements),
    [version?.document_requirements],
  );

  useEffect(() => {
    if (!intakeFormKey) {
      setSchema(null);
      setFormLoading(false);
      setFormLoadError("");
      return;
    }
    let active = true;
    setFormLoading(true);
    setFormLoadError("");
    void platform
      .callApi<{ forms?: AuthoringFormRecord[]; items?: AuthoringFormRecord[] }>({
        method: "GET",
        path: "/v1/authoring/forms?page_size=50",
      })
      .then(async (res) => {
        if (!active) return;
        if (!res.ok) {
          setFormLoadError(`Không tải được định nghĩa Form "${intakeFormKey}": ${res.problem.title}`);
          setFormLoading(false);
          return;
        }
        const list = res.data.forms ?? res.data.items ?? [];
        const matched = list.find(
          (f) => f.key === intakeFormKey || f.form_key === intakeFormKey || f.id === intakeFormKey,
        );
        if (!matched) {
          setFormLoadError(`Chưa tìm thấy Form "${intakeFormKey}" trong Authoring Studio — sử dụng form nhập cơ bản.`);
          setFormLoading(false);
          return;
        }
        let parsed = parseSchemaJson(matched.schema_json ?? matched.latest_version?.schema_json);
        if (!parsed && matched.id) {
          const detailRes = await platform.callApi<Record<string, unknown>>({
            method: "GET",
            path: `/v1/authoring/forms/${encodeURIComponent(matched.id)}`,
          });
          if (!active) return;
          if (detailRes.ok) {
            const payload = detailRes.data;
            const formObj = (payload.form ?? payload) as Record<string, unknown>;
            const versions = Array.isArray(payload.versions) ? (payload.versions as Array<Record<string, unknown>>) : [];
            parsed = parseSchemaJson(
              formObj.schema_json ?? versions[0]?.schema_json ?? payload.schema_json,
            );
          }
        }
        if (parsed) {
          setSchema(parsed);
          const defaults: Record<string, string> = {};
          for (const [key, prop] of Object.entries(parsed.properties)) {
            if (prop.default !== undefined && prop.default !== null) {
              defaults[key] = String(prop.default);
            }
          }
          setFieldValues(defaults);
        }
        setFormLoading(false);
      });
    return () => {
      active = false;
    };
  }, [platform, intakeFormKey]);

  const schemaEntries = useMemo(
    () => (schema ? Object.entries(schema.properties) : []),
    [schema],
  );
  const requiredSet = useMemo(
    () => new Set(schema?.required ?? []),
    [schema],
  );

  async function handleAttachFile(doc: NormalizedDocumentRequirement, file: File | null): Promise<void> {
    if (!file) return;
    setDocUploadErrors((prev) => ({ ...prev, [doc.id]: "" }));
    if (file.size <= 0 || file.size > MAX_UPLOAD_BYTES) {
      setDocUploadErrors((prev) => ({
        ...prev,
        [doc.id]: "Kích thước file phải lớn hơn 0 và không vượt quá 50 MiB.",
      }));
      return;
    }
    setUploadingDocId(doc.id);
    try {
      const mimeType = file.type || "application/octet-stream";
      const sha256 = await computeFileSha256Hex(file);
      const createRes = await platform.callApi<
        UploadSessionResponse,
        {
          owner_ref_type: string;
          owner_ref_id: string;
          file_name: string;
          declared_mime: string;
          declared_size_bytes: number;
        }
      >({
        method: "POST",
        path: "/v1/documents/uploads",
        body: {
          owner_ref_type: "CASE_INTAKE",
          owner_ref_id: intakeDraftId,
          file_name: file.name,
          declared_mime: mimeType,
          declared_size_bytes: file.size,
        },
        idempotencyKey: crypto.randomUUID(),
        commandId: crypto.randomUUID(),
      });
      if (!createRes.ok) {
        setDocUploadErrors((prev) => ({
          ...prev,
          [doc.id]: `Không khởi tạo được phiên tải lên: ${createRes.problem.title}`,
        }));
        return;
      }
      const session = createRes.data.upload_session;
      if (session.signed_upload_url && /^https?:\/\//i.test(session.signed_upload_url)) {
        const isLocalDev =
          typeof window !== "undefined" &&
          (window.location.hostname === "localhost" || window.location.hostname === "127.0.0.1");
        try {
          const putRes = await fetch(session.signed_upload_url, {
            method: "PUT",
            headers: { "Content-Type": mimeType },
            body: file,
          });
          if (!putRes.ok && !isLocalDev) {
            setDocUploadErrors((prev) => ({
              ...prev,
              [doc.id]: `Tải tệp lên kho lưu trữ thất bại (HTTP ${putRes.status}).`,
            }));
            return;
          }
        } catch (err) {
          if (!isLocalDev) {
            setDocUploadErrors((prev) => ({
              ...prev,
              [doc.id]: `Không thể tải tệp lên kho lưu trữ: ${err instanceof Error ? err.message : "Lỗi kết nối"}`,
            }));
            return;
          }
          // Local/dev signed URLs may point to an internal object-store stub; continue to finalize metadata.
        }
      }
      const finalizeRes = await platform.callApi<
        FinalizeUploadResponse,
        {
          expected_version: number;
          actual_size_bytes: number;
          detected_mime: string;
          content_sha256: string;
        }
      >({
        method: "POST",
        path: `/v1/documents/uploads/${encodeURIComponent(session.id)}/finalize`,
        body: {
          expected_version: session.version,
          actual_size_bytes: file.size,
          detected_mime: mimeType,
          content_sha256: sha256,
        },
        idempotencyKey: crypto.randomUUID(),
        commandId: crypto.randomUUID(),
      });
      if (!finalizeRes.ok) {
        setDocUploadErrors((prev) => ({
          ...prev,
          [doc.id]: `Không hoàn tất được tải lên: ${finalizeRes.problem.title}`,
        }));
        return;
      }
      const uploaded = finalizeRes.data.document;
      setAttachedDocs((prev) => ({
        ...prev,
        [doc.id]: {
          documentId: uploaded.id,
          uploadSessionId: session.id,
          fileName: uploaded.file_name || file.name,
          mimeType: uploaded.mime_type || mimeType,
          sizeBytes: uploaded.size_bytes || file.size,
          sha256,
          status: uploaded.status || "QUARANTINED",
        },
      }));
      setCheckedDocs((prev) => ({ ...prev, [doc.id]: true }));
    } catch (err) {
      setDocUploadErrors((prev) => ({
        ...prev,
        [doc.id]: err instanceof Error ? err.message : "Lỗi tải lên chứng từ.",
      }));
    } finally {
      setUploadingDocId("");
    }
  }

  async function handleSubmit(): Promise<void> {
    if (!version) {
      setSubmitError("Dịch vụ chưa có phiên bản PUBLISHED hợp lệ.");
      return;
    }

    if (intent) {
      setBusy(true);
      try {
        const retryRes = await platform.callApi<CreateCaseResponse, BuiltinCreateBody>({
          method: "POST",
          path: "/v1/customer-cases",
          body: intent.body,
          idempotencyKey: intent.key,
          commandId: intent.commandId,
        });
        if (!retryRes.ok) {
          setSubmitError(retryRes.problem.title);
          if (!retryRes.problem.retryable) setIntent(null);
          return;
        }
        setIntent(null);
        onCreated(retryRes.data.case.id);
      } finally {
        setBusy(false);
      }
      return;
    }

    const trimmedCustomer = customerRef.trim();
    if (!trimmedCustomer) {
      setSubmitError("Vui lòng nhập Mã khách hàng / Customer Reference.");
      return;
    }

    const intakePayload: Record<string, unknown> = {};
    for (const [key, prop] of schemaEntries) {
      const raw = (fieldValues[key] ?? "").trim();
      if (requiredSet.has(key) && raw === "") {
        setSubmitError(`Trường bắt buộc "${prop.title || key}" chưa được nhập.`);
        return;
      }
      if (raw === "") continue;
      if (prop.type === "number" || prop.type === "integer") {
        const num = Number(raw);
        if (Number.isNaN(num)) {
          setSubmitError(`Trường "${prop.title || key}" phải là số hợp lệ.`);
          return;
        }
        intakePayload[key] = prop.type === "integer" ? Math.trunc(num) : num;
      } else if (prop.type === "boolean") {
        intakePayload[key] = raw === "true";
      } else {
        intakePayload[key] = raw;
      }
    }

    const missingDoc = documents.find((doc) => doc.required && !checkedDocs[doc.id]);
    if (missingDoc) {
      setSubmitError(`Vui lòng xác nhận đã thu thập giấy tờ bắt buộc: "${missingDoc.label}".`);
      return;
    }

    if (documents.length > 0) {
      intakePayload._documents_confirmed = documents
        .filter((d) => checkedDocs[d.id])
        .map((d) => ({
          id: d.id,
          label: d.label,
          ...(attachedDocs[d.id] ? { document_id: attachedDocs[d.id]?.documentId } : {}),
        }));
    }
    const attachmentList = Object.entries(attachedDocs).map(([reqId, doc]) => ({
      requirement_id: reqId,
      document_id: doc.documentId,
      upload_session_id: doc.uploadSessionId,
      file_name: doc.fileName,
      mime_type: doc.mimeType,
      size_bytes: doc.sizeBytes,
      sha256: doc.sha256,
      status: doc.status,
    }));
    if (attachmentList.length > 0) {
      intakePayload._attachments = attachmentList;
    }
    if (freeformNote.trim()) {
      intakePayload._intake_note = freeformNote.trim();
    }

    const body: BuiltinCreateBody = {
      ...(offering.project_id ? { project_id: offering.project_id } : {}),
      customer_ref: trimmedCustomer,
      ...(branchRef.trim() ? { branch_ref: branchRef.trim() } : {}),
      offering_version_id: version.id,
      workflow_type: version.workflow_type,
      workflow_version: version.workflow_version,
      intake_payload: intakePayload,
    };
    const nextIntent: BuiltinCreateIntent = {
      body,
      key: crypto.randomUUID(),
      commandId: crypto.randomUUID(),
    };
    setIntent(nextIntent);
    setSubmitError("");
    setBusy(true);
    try {
      const result = await platform.callApi<CreateCaseResponse, BuiltinCreateBody>({
        method: "POST",
        path: "/v1/customer-cases",
        body: nextIntent.body,
        idempotencyKey: nextIntent.key,
        commandId: nextIntent.commandId,
      });
      if (!result.ok) {
        setSubmitError(result.problem.title);
        if (!result.problem.retryable) setIntent(null);
        return;
      }
      setIntent(null);
      onCreated(result.data.case.id);
    } finally {
      setBusy(false);
    }
  }

  return (
    <Stack spacing={2}>
      <Paper sx={{ p: 2 }}>
        <Stack direction={{ xs: "column", md: "row" }} justifyContent="space-between" alignItems={{ md: "center" }} spacing={1.5}>
          <Box>
            <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
              <Typography variant="h6" fontWeight={700}>
                {offering.name}
              </Typography>
              <Chip size="small" label={offering.code} />
              {version ? <Chip size="small" color="primary" variant="outlined" label={`v${version.version_number}`} /> : null}
              <Chip size="small" color="success" variant="outlined" label="Built-in Intake Form" />
            </Stack>
            <Typography variant="body2" color="text.secondary" sx={{ mt: 0.5 }}>
              {offering.description || "Khởi tạo hồ sơ dịch vụ trực tiếp qua Built-in Form của nền tảng."}
            </Typography>
            {version ? (
              <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 0.5 }}>
                Workflow: {version.workflow_type}@{version.workflow_version}
                {offering.project_id ? ` · Project: ${offering.project_id}` : ""}
                {version.sla_policy_ref ? ` · SLA: ${version.sla_policy_ref}` : ""}
                {intakeFormKey ? ` · Form Key: ${intakeFormKey}` : ""}
              </Typography>
            ) : null}
          </Box>
          <Button variant="outlined" onClick={onBack} disabled={busy}>
            ← Quay lại danh mục dịch vụ
          </Button>
        </Stack>
      </Paper>

      <Paper sx={{ p: 2.5 }}>
        <Stack spacing={2}>
          <Typography variant="subtitle1" fontWeight={700}>
            1. Thông tin định danh hồ sơ
          </Typography>
          <Stack direction={{ xs: "column", md: "row" }} spacing={2}>
            <TextField
              required
              fullWidth
              label="Mã khách hàng / Customer Reference"
              placeholder="VD: CIF-2026-000188"
              value={customerRef}
              onChange={(e) => setCustomerRef(e.target.value)}
              disabled={busy || intent !== null}
            />
            <TextField
              fullWidth
              label="Đơn vị / Chi nhánh (Branch Ref - tùy chọn)"
              placeholder="VD: HN-HOANKIEM-01"
              value={branchRef}
              onChange={(e) => setBranchRef(e.target.value)}
              disabled={busy || intent !== null}
            />
          </Stack>

          <Divider />

          <Typography variant="subtitle1" fontWeight={700}>
            2. Dữ liệu nghiệp vụ ({schema?.title || intakeFormKey || "Thông tin bổ sung"})
          </Typography>

          {formLoading ? <LoadingPanel label={`Đang tải JSON Schema cho form ${intakeFormKey}...`} /> : null}
          {formLoadError ? <Alert severity="info">{formLoadError}</Alert> : null}

          {!formLoading && schemaEntries.length > 0 ? (
            <Box
              sx={{
                display: "grid",
                gridTemplateColumns: { xs: "1fr", md: "repeat(2, minmax(0, 1fr))" },
                gap: 2,
              }}
            >
              {schemaEntries.map(([key, prop]) => {
                const label = prop.title || key;
                const isRequired = requiredSet.has(key);
                const val = fieldValues[key] ?? "";
                if (Array.isArray(prop.enum) && prop.enum.length > 0) {
                  return (
                    <FormControl key={key} fullWidth required={isRequired} disabled={busy || intent !== null}>
                      <InputLabel id={`intake-field-${key}`}>{label}</InputLabel>
                      <Select
                        labelId={`intake-field-${key}`}
                        label={label}
                        value={val}
                        onChange={(e) =>
                          setFieldValues((prev) => ({ ...prev, [key]: String(e.target.value) }))
                        }
                      >
                        <MenuItem value="">-- Chọn --</MenuItem>
                        {prop.enum.map((opt) => (
                          <MenuItem key={String(opt)} value={String(opt)}>
                            {String(opt)}
                          </MenuItem>
                        ))}
                      </Select>
                    </FormControl>
                  );
                }
                if (prop.type === "boolean") {
                  return (
                    <FormControl key={key} fullWidth required={isRequired} disabled={busy || intent !== null}>
                      <InputLabel id={`intake-field-${key}`}>{label}</InputLabel>
                      <Select
                        labelId={`intake-field-${key}`}
                        label={label}
                        value={val}
                        onChange={(e) =>
                          setFieldValues((prev) => ({ ...prev, [key]: String(e.target.value) }))
                        }
                      >
                        <MenuItem value="">-- Chọn --</MenuItem>
                        <MenuItem value="true">Có (Yes)</MenuItem>
                        <MenuItem value="false">Không (No)</MenuItem>
                      </Select>
                    </FormControl>
                  );
                }
                const isDate = prop.format === "date";
                const isNumber = prop.type === "number" || prop.type === "integer";
                const isMultiline = prop.format === "textarea" || (prop.maxLength !== undefined && prop.maxLength > 200);
                return (
                  <TextField
                    key={key}
                    fullWidth
                    required={isRequired}
                    label={label}
                    helperText={prop.description}
                    type={isDate ? "date" : isNumber ? "number" : "text"}
                    multiline={isMultiline}
                    minRows={isMultiline ? 3 : undefined}
                    InputLabelProps={isDate ? { shrink: true } : undefined}
                    value={val}
                    onChange={(e) =>
                      setFieldValues((prev) => ({ ...prev, [key]: e.target.value }))
                    }
                    disabled={busy || intent !== null}
                  />
                );
              })}
            </Box>
          ) : !formLoading ? (
            <TextField
              fullWidth
              multiline
              minRows={3}
              label="Ghi chú / Thông tin tiếp nhận ban đầu"
              placeholder="Nhập ghi chú nghiệp vụ ban đầu cho hồ sơ..."
              value={freeformNote}
              onChange={(e) => setFreeformNote(e.target.value)}
              disabled={busy || intent !== null}
            />
          ) : null}

          {documents.length > 0 ? (
            <>
              <Divider />
              <Typography variant="subtitle1" fontWeight={700}>
                3. Checklist hồ sơ / Chứng từ yêu cầu
              </Typography>
              <Stack spacing={1}>
                {documents.map((doc) => {
                  const checked = Boolean(checkedDocs[doc.id]);
                  const attached = attachedDocs[doc.id];
                  const isUploading = uploadingDocId === doc.id;
                  const docErr = docUploadErrors[doc.id];
                  return (
                    <Paper
                      key={doc.id}
                      variant="outlined"
                      sx={{
                        p: 1.5,
                        borderColor: attached ? "success.main" : checked ? "primary.main" : "divider",
                      }}
                    >
                      <Stack spacing={1}>
                        <Stack
                          direction={{ xs: "column", sm: "row" }}
                          alignItems={{ sm: "center" }}
                          justifyContent="space-between"
                          gap={1.5}
                        >
                          <Box>
                            <Stack direction="row" spacing={1} alignItems="center" flexWrap="wrap" useFlexGap>
                              <Typography variant="body2" fontWeight={600}>
                                {doc.label}
                              </Typography>
                              {doc.required ? (
                                <Chip size="small" color="warning" variant="outlined" label="Bắt buộc" />
                              ) : (
                                <Chip size="small" variant="outlined" label="Tùy chọn" />
                              )}
                              {attached ? (
                                <Chip
                                  size="small"
                                  color="success"
                                  label={`${attached.fileName} (${Math.max(1, Math.round(attached.sizeBytes / 1024))} KB)`}
                                />
                              ) : null}
                            </Stack>
                            {attached ? (
                              <Typography variant="caption" color="text.secondary" display="block" sx={{ mt: 0.25 }}>
                                Document ID: {attached.documentId} · Trạng thái: {attached.status}
                              </Typography>
                            ) : null}
                          </Box>
                          <Stack direction="row" spacing={1} alignItems="center">
                            <Button
                              component="label"
                              size="small"
                              variant="outlined"
                              disabled={busy || intent !== null || isUploading}
                            >
                              {isUploading ? "Đang tải lên..." : attached ? "Đổi file" : "Đính kèm file"}
                              <input
                                type="file"
                                hidden
                                onChange={(e) => {
                                  const file = e.target.files?.[0] ?? null;
                                  e.target.value = "";
                                  void handleAttachFile(doc, file);
                                }}
                              />
                            </Button>
                            <Button
                              size="small"
                              variant={checked ? "contained" : "outlined"}
                              color={checked ? "success" : "primary"}
                              disabled={busy || intent !== null || isUploading}
                              onClick={() =>
                                setCheckedDocs((prev) => ({ ...prev, [doc.id]: !prev[doc.id] }))
                              }
                            >
                              {checked ? "Đã kiểm tra ✓" : "Xác nhận đủ"}
                            </Button>
                          </Stack>
                        </Stack>
                        {docErr ? <Alert severity="error">{docErr}</Alert> : null}
                      </Stack>
                    </Paper>
                  );
                })}
              </Stack>
            </>
          ) : null}

          {submitError ? <Alert severity="error">{submitError}</Alert> : null}
          {intent ? (
            <Alert severity="warning">
              Trạng thái xử lý từ server chưa xác định. Nhấn nút bên dưới để gửi lại với cùng Idempotency-Key (không tạo trùng hồ sơ).
            </Alert>
          ) : null}

          <Stack direction="row" spacing={1.5} justifyContent="flex-end">
            <Button variant="outlined" onClick={onBack} disabled={busy}>
              Hủy
            </Button>
            <Button
              variant="contained"
              color="success"
              disabled={busy || formLoading}
              onClick={() => void handleSubmit()}
            >
              {busy ? "Đang khởi tạo hồ sơ..." : intent ? "Thử lại yêu cầu tạo hồ sơ" : "Khởi tạo hồ sơ"}
            </Button>
          </Stack>
        </Stack>
      </Paper>
    </Stack>
  );
}
