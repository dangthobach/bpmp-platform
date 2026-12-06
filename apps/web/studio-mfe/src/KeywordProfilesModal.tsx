import React, { useMemo, useRef, useState } from 'react';
import useSWR from 'swr';
import type { PlatformServices } from '@ods/mfe-contract';
import { Download, Pencil, Plus, Trash2, Upload, X } from 'lucide-react';
import { commandKey, rows, send } from './api';

export interface KeywordProfileItemDto {
  keyword: string;
  label: string;
  format: string;
  width_px: number;
  align: string;
  order: number;
  visible: boolean;
  sortable: boolean;
  searchable: boolean;
}

export interface KeywordProfileDto {
  id: string;
  tenant_id?: string;
  project_id?: string;
  process_model_id?: string;
  name: string;
  description?: string;
  content_max_line: number;
  items: KeywordProfileItemDto[];
  revision: number;
}

export interface KeywordProfileAssignmentDto {
  id: string;
  profile_id: string;
  profile_name?: string;
  scope_type: string;
  scope_id: string;
}

export interface ProjectSummaryOption {
  id: string;
  project_key: string;
  name: string;
}

export interface ProcessModelSummaryOption {
  id: string;
  model_key: string;
  name: string;
  project_id?: string;
}

interface KeywordProfilesModalProps {
  open: boolean;
  platform: PlatformServices;
  projects: ProjectSummaryOption[];
  models: ProcessModelSummaryOption[];
  initialProjectId?: string;
  initialModelId?: string;
  onClose: () => void;
}

const STANDARD_KEYWORDS = [
  'recordCode',
  'processInstanceKey',
  'currentStep',
  'status',
  'assignee',
  'startedBy',
  'createdAt',
  'updatedAt',
  'keyword1',
  'keyword2',
  'keyword3',
  'keyword4',
  'keyword5',
  'varInteger1',
  'varInteger2',
  'varDecimal1',
  'varDate1',
];

const FORMAT_OPTIONS = [
  { value: 'TEXT', label: 'Văn bản' },
  { value: 'NUMBER', label: 'Số (1,234.567)' },
  { value: 'DATETIME', label: 'Ngày giờ (26/11/2026 14:05:09)' },
  { value: 'DATE', label: 'Ngày (26/11/2026)' },
  { value: 'CURRENCY', label: 'Tiền tệ' },
  { value: 'BOOLEAN', label: 'Đúng / Sai' },
  { value: 'BADGE', label: 'Nhãn trạng thái' },
];

const KEYWORD_KEY_REGEX = /^[a-zA-Z][a-zA-Z0-9_.-]{0,63}$/;

export function validateKeywordProfileImportJson(raw: string): {
  valid: boolean;
  error?: string;
  contentMaxLine?: number;
  items?: KeywordProfileItemDto[];
} {
  if (raw.length > 256 * 1024) {
    return { valid: false, error: 'File JSON vượt quá giới hạn 256 KB.' };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return { valid: false, error: 'Nội dung không phải JSON hợp lệ.' };
  }
  const obj = typeof parsed === 'object' && parsed !== null ? (parsed as Record<string, unknown>) : null;
  const rawItems = Array.isArray(parsed) ? parsed : Array.isArray(obj?.items) ? obj.items : null;
  if (!rawItems) {
    return { valid: false, error: 'JSON phải là mảng items hoặc object chứa thuộc tính "items".' };
  }
  if (rawItems.length > 100) {
    return { valid: false, error: 'Tối đa 100 keyword trong một profile.' };
  }
  const seen = new Set<string>();
  const items: KeywordProfileItemDto[] = [];
  for (let i = 0; i < rawItems.length; i++) {
    const entry = rawItems[i];
    if (typeof entry !== 'object' || entry === null) {
      return { valid: false, error: `Dòng ${i + 1}: phần tử không hợp lệ.` };
    }
    const r = entry as Record<string, unknown>;
    const keyword = String(r.keyword ?? '').trim();
    const label = String(r.label ?? '').trim();
    if (!KEYWORD_KEY_REGEX.test(keyword)) {
      return { valid: false, error: `Dòng ${i + 1}: keyword "${keyword}" không đúng định dạng định danh.` };
    }
    if (!label) {
      return { valid: false, error: `Dòng ${i + 1}: label không được để trống.` };
    }
    const lower = keyword.toLowerCase();
    if (seen.has(lower)) {
      return { valid: false, error: `Dòng ${i + 1}: trùng keyword "${keyword}".` };
    }
    seen.add(lower);
    const format = String(r.format ?? 'TEXT').toUpperCase();
    if (!FORMAT_OPTIONS.some((f) => f.value === format)) {
      return { valid: false, error: `Dòng ${i + 1}: format "${format}" không được hỗ trợ.` };
    }
    const align = String(r.align ?? 'LEFT').toUpperCase();
    if (!['LEFT', 'CENTER', 'RIGHT'].includes(align)) {
      return { valid: false, error: `Dòng ${i + 1}: align "${align}" không hợp lệ.` };
    }
    const widthPx = Number(r.width_px ?? r.widthPx ?? 120);
    if (!Number.isFinite(widthPx) || widthPx < 40 || widthPx > 800) {
      return { valid: false, error: `Dòng ${i + 1}: width_px phải trong khoảng 40..800.` };
    }
    items.push({
      keyword,
      label,
      format,
      width_px: Math.round(widthPx),
      align,
      order: Number.isFinite(Number(r.order)) ? Number(r.order) : i,
      visible: r.visible !== undefined ? Boolean(r.visible) : true,
      sortable: r.sortable !== undefined ? Boolean(r.sortable) : true,
      searchable: r.searchable !== undefined ? Boolean(r.searchable) : false,
    });
  }
  const contentMaxLine = Number(obj?.content_max_line ?? obj?.contentMaxLine ?? 8);
  return {
    valid: true,
    contentMaxLine: Number.isFinite(contentMaxLine) && contentMaxLine >= 1 && contentMaxLine <= 50 ? Math.round(contentMaxLine) : 8,
    items,
  };
}

export const KeywordProfilesModal: React.FC<KeywordProfilesModalProps> = ({
  open,
  platform,
  projects,
  models,
  initialProjectId = '',
  initialModelId = '',
  onClose,
}) => {
  const [activeTab, setActiveTab] = useState<'profiles' | 'assignments'>('profiles');
  const [filterProjectId, setFilterProjectId] = useState(initialProjectId);
  const [filterModelId, setFilterModelId] = useState(initialModelId);
  const [statusMessage, setStatusMessage] = useState<{ kind: 'ok' | 'err'; text: string } | null>(null);

  // Create Profile inline form
  const [showCreateProfile, setShowCreateProfile] = useState(false);
  const [newProfileName, setNewProfileName] = useState('');
  const [newProfileDesc, setNewProfileDesc] = useState('');
  const [newProfileProjectId, setNewProfileProjectId] = useState(initialProjectId);
  const [newProfileModelId, setNewProfileModelId] = useState(initialModelId);

  // Edit Keywords sub-modal
  const [editingProfile, setEditingProfile] = useState<KeywordProfileDto | null>(null);
  const [editItems, setEditItems] = useState<KeywordProfileItemDto[]>([]);
  const [editMaxLine, setEditMaxLine] = useState<number>(8);
  const [savingKeywords, setSavingKeywords] = useState(false);
  const importInputRef = useRef<HTMLInputElement | null>(null);

  // Assignments form & filters
  const [assignEditingId, setAssignEditingId] = useState<string | null>(null);
  const [assignProfileId, setAssignProfileId] = useState('');
  const [assignScopeType, setAssignScopeType] = useState('PROCESS');
  const [assignScopeId, setAssignScopeId] = useState('');
  const [filterAssignType, setFilterAssignType] = useState('');
  const [searchAssignScope, setSearchAssignScope] = useState('');

  const profilesQuery = useMemo(() => {
    const params = new URLSearchParams({ page_size: '100' });
    if (filterProjectId) params.set('project_id', filterProjectId);
    if (filterModelId) params.set('process_model_id', filterModelId);
    return `/v1/authoring/keyword-profiles?${params.toString()}`;
  }, [filterProjectId, filterModelId]);

  const assignmentsQuery = useMemo(() => {
    const params = new URLSearchParams({ page_size: '100' });
    if (filterAssignType) params.set('scope_type', filterAssignType);
    if (searchAssignScope.trim()) params.set('search_scope_id', searchAssignScope.trim());
    return `/v1/authoring/keyword-profile-assignments?${params.toString()}`;
  }, [filterAssignType, searchAssignScope]);

  const profilesSwr = useSWR(open ? ['kw-profiles', profilesQuery] : null, () => send(platform.callApi, 'GET', profilesQuery));
  const assignmentsSwr = useSWR(open ? ['kw-assignments', assignmentsQuery] : null, () => send(platform.callApi, 'GET', assignmentsQuery));

  const profiles = useMemo<KeywordProfileDto[]>(() => {
    if (!profilesSwr.data?.ok) return [];
    return rows(profilesSwr.data.data, 'profiles').map((r) => ({
      id: String(r.id ?? ''),
      tenant_id: String(r.tenant_id ?? ''),
      project_id: String(r.project_id ?? ''),
      process_model_id: String(r.process_model_id ?? ''),
      name: String(r.name ?? ''),
      description: String(r.description ?? ''),
      content_max_line: Number(r.content_max_line ?? 8),
      items: Array.isArray(r.items)
        ? r.items.map((it: Record<string, unknown>, idx: number) => ({
            keyword: String(it.keyword ?? ''),
            label: String(it.label ?? ''),
            format: String(it.format ?? 'TEXT'),
            width_px: Number(it.width_px ?? 120),
            align: String(it.align ?? 'LEFT'),
            order: Number(it.order ?? idx),
            visible: Boolean(it.visible ?? true),
            sortable: Boolean(it.sortable ?? true),
            searchable: Boolean(it.searchable ?? false),
          }))
        : [],
      revision: Number(r.revision ?? 1),
    }));
  }, [profilesSwr.data]);

  const assignments = useMemo<KeywordProfileAssignmentDto[]>(() => {
    if (!assignmentsSwr.data?.ok) return [];
    return rows(assignmentsSwr.data.data, 'assignments').map((r) => ({
      id: String(r.id ?? ''),
      profile_id: String(r.profile_id ?? ''),
      profile_name: String(r.profile_name ?? ''),
      scope_type: String(r.scope_type ?? ''),
      scope_id: String(r.scope_id ?? ''),
    }));
  }, [assignmentsSwr.data]);

  if (!open) return null;

  const openEditKeywords = (profile: KeywordProfileDto) => {
    setEditingProfile(profile);
    setEditMaxLine(profile.content_max_line || 8);
    setEditItems(profile.items.map((it) => ({ ...it })));
    setStatusMessage(null);
  };

  const handleCreateProfile = async () => {
    if (!newProfileName.trim()) return;
    const res = await send(
      platform.callApi,
      'POST',
      '/v1/authoring/keyword-profiles',
      {
        name: newProfileName.trim(),
        description: newProfileDesc.trim(),
        project_id: newProfileProjectId || undefined,
        process_model_id: newProfileModelId || undefined,
        content_max_line: 8,
        items: [],
      },
      commandKey(),
    );
    if (!res.ok) {
      setStatusMessage({ kind: 'err', text: `${res.problem.title}: ${res.problem.detail ?? res.problem.code}` });
      return;
    }
    setNewProfileName('');
    setNewProfileDesc('');
    setShowCreateProfile(false);
    setStatusMessage({ kind: 'ok', text: 'Đã tạo Keyword Profile mới.' });
    await profilesSwr.mutate();
  };

  const handleDeleteProfile = async (id: string) => {
    const res = await send(platform.callApi, 'DELETE', `/v1/authoring/keyword-profiles/${encodeURIComponent(id)}`, undefined, commandKey());
    if (!res.ok) {
      setStatusMessage({ kind: 'err', text: `${res.problem.title}: ${res.problem.detail ?? res.problem.code}` });
      return;
    }
    setStatusMessage({ kind: 'ok', text: 'Đã xóa Keyword Profile.' });
    await profilesSwr.mutate();
    await assignmentsSwr.mutate();
  };

  const handleSaveKeywords = async () => {
    if (!editingProfile) return;
    setSavingKeywords(true);
    try {
      const res = await send(
        platform.callApi,
        'PUT',
        `/v1/authoring/keyword-profiles/${encodeURIComponent(editingProfile.id)}`,
        {
          expected_revision: editingProfile.revision,
          project_id: editingProfile.project_id || undefined,
          process_model_id: editingProfile.process_model_id || undefined,
          name: editingProfile.name,
          description: editingProfile.description ?? '',
          content_max_line: editMaxLine,
          items: editItems,
        },
        commandKey(),
      );
      if (!res.ok) {
        setStatusMessage({ kind: 'err', text: `${res.problem.title}: ${res.problem.detail ?? res.problem.code}` });
        return;
      }
      setEditingProfile(null);
      setStatusMessage({ kind: 'ok', text: 'Đã lưu cấu hình Keywords.' });
      await profilesSwr.mutate();
    } finally {
      setSavingKeywords(false);
    }
  };

  const handleExportJson = () => {
    if (!editingProfile) return;
    const payload = {
      schemaVersion: 1,
      profileName: editingProfile.name,
      content_max_line: editMaxLine,
      items: editItems,
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${editingProfile.name.replace(/[^a-zA-Z0-9_-]+/g, '_')}_keywords.json`;
    a.click();
    URL.revokeObjectURL(url);
  };

  const handleImportJsonFile = (file: File) => {
    const reader = new FileReader();
    reader.onload = () => {
      const raw = typeof reader.result === 'string' ? reader.result : '';
      const validated = validateKeywordProfileImportJson(raw);
      if (!validated.valid || !validated.items) {
        setStatusMessage({ kind: 'err', text: validated.error ?? 'File JSON không hợp lệ.' });
        return;
      }
      setEditItems(validated.items);
      if (validated.contentMaxLine) setEditMaxLine(validated.contentMaxLine);
      setStatusMessage({ kind: 'ok', text: `Đã nạp ${validated.items.length} keywords từ file JSON (nhấn Save Keywords để lưu).` });
    };
    reader.readAsText(file);
  };

  const handleSaveAssignment = async () => {
    if (!assignProfileId || (assignScopeType !== 'TENANT' && !assignScopeId.trim())) return;
    const method = assignEditingId ? 'PUT' : 'POST';
    const path = assignEditingId
      ? `/v1/authoring/keyword-profile-assignments/${encodeURIComponent(assignEditingId)}`
      : '/v1/authoring/keyword-profile-assignments';
    const res = await send(
      platform.callApi,
      method,
      path,
      {
        profile_id: assignProfileId,
        scope_type: assignScopeType,
        scope_id: assignScopeId.trim(),
      },
      commandKey(),
    );
    if (!res.ok) {
      setStatusMessage({ kind: 'err', text: `${res.problem.title}: ${res.problem.detail ?? res.problem.code}` });
      return;
    }
    setAssignEditingId(null);
    setAssignProfileId('');
    setAssignScopeId('');
    setStatusMessage({ kind: 'ok', text: assignEditingId ? 'Đã cập nhật Profile Assignment.' : 'Đã tạo Profile Assignment.' });
    await assignmentsSwr.mutate();
  };

  const handleDeleteAssignment = async (id: string) => {
    const res = await send(platform.callApi, 'DELETE', `/v1/authoring/keyword-profile-assignments/${encodeURIComponent(id)}`, undefined, commandKey());
    if (!res.ok) {
      setStatusMessage({ kind: 'err', text: `${res.problem.title}: ${res.problem.detail ?? res.problem.code}` });
      return;
    }
    setStatusMessage({ kind: 'ok', text: 'Đã xóa Profile Assignment.' });
    await assignmentsSwr.mutate();
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/50 backdrop-blur-xs p-4">
      <div className="bg-white rounded-xl shadow-2xl border border-slate-200 w-full max-w-5xl max-h-[88vh] flex flex-col overflow-hidden">
        <div className="flex items-center justify-between px-6 py-4 border-b border-slate-200">
          <h2 className="text-base font-bold text-slate-800">Global Keyword Profiles</h2>
          <button type="button" onClick={onClose} className="p-1 text-slate-400 hover:text-slate-700 cursor-pointer">
            <X className="w-5 h-5" />
          </button>
        </div>

        {/* Tabs */}
        <div className="px-6 pt-3 border-b border-slate-200 flex gap-2">
          <button
            type="button"
            onClick={() => setActiveTab('profiles')}
            className={`px-6 py-2 text-sm font-semibold rounded-t-lg border-b-2 cursor-pointer ${
              activeTab === 'profiles' ? 'border-emerald-600 text-emerald-700 bg-emerald-50/40' : 'border-transparent text-slate-500 hover:text-slate-700'
            }`}
          >
            Profiles
          </button>
          <button
            type="button"
            onClick={() => setActiveTab('assignments')}
            className={`px-6 py-2 text-sm font-semibold rounded-t-lg border-b-2 cursor-pointer ${
              activeTab === 'assignments' ? 'border-emerald-600 text-emerald-700 bg-emerald-50/40' : 'border-transparent text-slate-500 hover:text-slate-700'
            }`}
          >
            Profile Assignments
          </button>
        </div>

        {statusMessage && (
          <div className={`mx-6 mt-3 px-3 py-2 rounded-lg text-xs font-medium ${statusMessage.kind === 'ok' ? 'bg-emerald-50 text-emerald-800 border border-emerald-200' : 'bg-rose-50 text-rose-800 border border-rose-200'}`}>
            {statusMessage.text}
          </div>
        )}

        <div className="flex-1 overflow-auto p-6">
          {activeTab === 'profiles' ? (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-2 text-xs">
                  <select
                    value={filterProjectId}
                    onChange={(e) => {
                      setFilterProjectId(e.target.value);
                      setFilterModelId('');
                    }}
                    className="px-3 py-1.5 border border-slate-300 rounded-lg bg-white text-slate-700"
                  >
                    <option value="">Tất cả Projects</option>
                    {projects.map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.name} ({p.project_key})
                      </option>
                    ))}
                  </select>
                  <select
                    value={filterModelId}
                    onChange={(e) => setFilterModelId(e.target.value)}
                    className="px-3 py-1.5 border border-slate-300 rounded-lg bg-white text-slate-700"
                  >
                    <option value="">Tất cả App Models</option>
                    {models
                      .filter((m) => !filterProjectId || m.project_id === filterProjectId)
                      .map((m) => (
                        <option key={m.id} value={m.id}>
                          {m.name} ({m.model_key})
                        </option>
                      ))}
                  </select>
                </div>
                <button
                  type="button"
                  onClick={() => setShowCreateProfile((s) => !s)}
                  className="px-3.5 py-1.5 bg-emerald-600 hover:bg-emerald-500 text-white rounded-lg text-xs font-semibold cursor-pointer"
                >
                  Create Profile
                </button>
              </div>

              {showCreateProfile && (
                <div className="p-4 rounded-xl border border-emerald-200 bg-emerald-50/40 grid grid-cols-1 md:grid-cols-2 gap-3 text-xs">
                  <input
                    value={newProfileName}
                    onChange={(e) => setNewProfileName(e.target.value)}
                    placeholder="Tên Profile (vd: PDM SME Loan Keywords)"
                    className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  />
                  <input
                    value={newProfileDesc}
                    onChange={(e) => setNewProfileDesc(e.target.value)}
                    placeholder="Mô tả chi tiết"
                    className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  />
                  <select
                    value={newProfileProjectId}
                    onChange={(e) => setNewProfileProjectId(e.target.value)}
                    className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  >
                    <option value="">Global (không gắn Project)</option>
                    {projects.map((p) => (
                      <option key={p.id} value={p.id}>{p.name}</option>
                    ))}
                  </select>
                  <select
                    value={newProfileModelId}
                    onChange={(e) => setNewProfileModelId(e.target.value)}
                    className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  >
                    <option value="">Không gắn riêng App Model</option>
                    {models
                      .filter((m) => !newProfileProjectId || m.project_id === newProfileProjectId)
                      .map((m) => (
                        <option key={m.id} value={m.id}>{m.name} ({m.model_key})</option>
                      ))}
                  </select>
                  <div className="md:col-span-2 flex justify-end gap-2">
                    <button type="button" onClick={() => setShowCreateProfile(false)} className="px-3 py-1.5 rounded-lg border border-slate-300 bg-white text-slate-600 cursor-pointer">
                      Cancel
                    </button>
                    <button type="button" onClick={() => void handleCreateProfile()} className="px-4 py-1.5 rounded-lg bg-emerald-600 text-white font-semibold cursor-pointer">
                      Lưu Profile
                    </button>
                  </div>
                </div>
              )}

              <div className="border border-slate-200 rounded-xl overflow-hidden">
                <table className="w-full text-xs text-left">
                  <thead className="bg-slate-50 border-b border-slate-200 text-slate-600 font-semibold">
                    <tr>
                      <th className="px-4 py-2.5">Profile</th>
                      <th className="px-4 py-2.5">Chi tiết</th>
                      <th className="px-4 py-2.5">Items</th>
                      <th className="px-4 py-2.5 text-right">Thao tác</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-100">
                    {profiles.length === 0 ? (
                      <tr>
                        <td colSpan={4} className="px-4 py-8 text-center text-slate-400">
                          Chưa có Keyword Profile nào. Nhấn &quot;Create Profile&quot; để bắt đầu.
                        </td>
                      </tr>
                    ) : (
                      profiles.map((p) => (
                        <tr key={p.id} className="hover:bg-slate-50/70">
                          <td className="px-4 py-2.5">
                            <button
                              type="button"
                              onClick={() => openEditKeywords(p)}
                              className="text-emerald-700 font-semibold hover:underline cursor-pointer"
                            >
                              {p.name}
                            </button>
                          </td>
                          <td className="px-4 py-2.5 text-slate-600">{p.description || '—'}</td>
                          <td className="px-4 py-2.5 font-mono text-slate-700">{p.items.length}</td>
                          <td className="px-4 py-2.5 text-right">
                            <div className="inline-flex items-center gap-2">
                              <button type="button" onClick={() => openEditKeywords(p)} title="Edit Keywords" className="p-1 text-slate-600 hover:text-emerald-700 cursor-pointer">
                                <Pencil className="w-4 h-4" />
                              </button>
                              <button type="button" onClick={() => void handleDeleteProfile(p.id)} title="Delete" className="p-1 text-rose-500 hover:text-rose-700 cursor-pointer">
                                <Trash2 className="w-4 h-4" />
                              </button>
                            </div>
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          ) : (
            <div className="space-y-4">
              {/* Assignment create/edit form */}
              <div className="p-4 rounded-xl border border-slate-200 bg-slate-50/70 grid grid-cols-1 md:grid-cols-3 gap-3 text-xs">
                <div>
                  <label className="block font-semibold text-slate-600 mb-1">Profile</label>
                  <select
                    value={assignProfileId}
                    onChange={(e) => setAssignProfileId(e.target.value)}
                    className="w-full px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  >
                    <option value="">Select profile</option>
                    {profiles.map((p) => (
                      <option key={p.id} value={p.id}>{p.name}</option>
                    ))}
                  </select>
                </div>
                <div>
                  <label className="block font-semibold text-slate-600 mb-1">Scope Type</label>
                  <select
                    value={assignScopeType}
                    onChange={(e) => {
                      setAssignScopeType(e.target.value);
                      setAssignScopeId('');
                    }}
                    className="w-full px-3 py-2 border border-slate-300 rounded-lg bg-white"
                  >
                    <option value="TENANT">Tenant</option>
                    <option value="PROJECT">Project</option>
                    <option value="PROCESS">Process (App Model)</option>
                    <option value="USER">User</option>
                    <option value="GROUP">Group</option>
                  </select>
                </div>
                <div>
                  <label className="block font-semibold text-slate-600 mb-1">Scope ID</label>
                  {assignScopeType === 'PROJECT' && projects.length > 0 ? (
                    <select value={assignScopeId} onChange={(e) => setAssignScopeId(e.target.value)} className="w-full px-3 py-2 border border-slate-300 rounded-lg bg-white">
                      <option value="">Chọn Project</option>
                      {projects.map((p) => (
                        <option key={p.id} value={p.id}>{p.name} ({p.project_key})</option>
                      ))}
                    </select>
                  ) : assignScopeType === 'PROCESS' && models.length > 0 ? (
                    <select value={assignScopeId} onChange={(e) => setAssignScopeId(e.target.value)} className="w-full px-3 py-2 border border-slate-300 rounded-lg bg-white">
                      <option value="">Chọn App Model (workflow_type)</option>
                      {models.map((m) => (
                        <option key={m.id} value={m.model_key}>{m.name} ({m.model_key})</option>
                      ))}
                    </select>
                  ) : (
                    <input
                      value={assignScopeId}
                      onChange={(e) => setAssignScopeId(e.target.value)}
                      placeholder={assignScopeType === 'TENANT' ? 'Mặc định theo tenant hiện tại' : 'UserId / ProcessKey / GroupId'}
                      className="w-full px-3 py-2 border border-slate-300 rounded-lg bg-white"
                    />
                  )}
                </div>
                <div className="md:col-span-3 flex justify-end gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setAssignEditingId(null);
                      setAssignProfileId('');
                      setAssignScopeId('');
                    }}
                    className="px-3 py-1.5 rounded-lg border border-slate-300 bg-white text-slate-600 cursor-pointer"
                  >
                    Cancel
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleSaveAssignment()}
                    className="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-semibold cursor-pointer"
                  >
                    {assignEditingId ? 'Update' : 'Create'}
                  </button>
                </div>
              </div>

              {/* Filter bar */}
              <div className="grid grid-cols-1 md:grid-cols-2 gap-3 text-xs">
                <select
                  value={filterAssignType}
                  onChange={(e) => setFilterAssignType(e.target.value)}
                  className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                >
                  <option value="">All Types</option>
                  <option value="TENANT">TENANT</option>
                  <option value="PROJECT">PROJECT</option>
                  <option value="PROCESS">PROCESS</option>
                  <option value="USER">USER</option>
                  <option value="GROUP">GROUP</option>
                </select>
                <input
                  value={searchAssignScope}
                  onChange={(e) => setSearchAssignScope(e.target.value)}
                  placeholder="Search by scope ID"
                  className="px-3 py-2 border border-slate-300 rounded-lg bg-white"
                />
              </div>

              {/* Assignments table */}
              <div className="border border-slate-200 rounded-xl overflow-hidden">
                <table className="w-full text-xs text-left">
                  <thead className="bg-slate-50 border-b border-slate-200 text-slate-600 font-semibold">
                    <tr>
                      <th className="px-4 py-2.5">Profile</th>
                      <th className="px-4 py-2.5">Type</th>
                      <th className="px-4 py-2.5">Scope ID</th>
                      <th className="px-4 py-2.5 text-right">Thao tác</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-slate-100">
                    {assignments.length === 0 ? (
                      <tr>
                        <td colSpan={4} className="px-4 py-8 text-center text-slate-400">
                          Chưa có Profile Assignment nào.
                        </td>
                      </tr>
                    ) : (
                      assignments.map((a) => (
                        <tr key={a.id} className="hover:bg-slate-50/70">
                          <td className="px-4 py-2.5 font-semibold text-emerald-700">{a.profile_name || a.profile_id}</td>
                          <td className="px-4 py-2.5 font-mono text-slate-700">{a.scope_type}</td>
                          <td className="px-4 py-2.5 font-mono text-slate-800">{a.scope_id}</td>
                          <td className="px-4 py-2.5 text-right">
                            <div className="inline-flex items-center gap-2">
                              <button
                                type="button"
                                onClick={() => {
                                  setAssignEditingId(a.id);
                                  setAssignProfileId(a.profile_id);
                                  setAssignScopeType(a.scope_type);
                                  setAssignScopeId(a.scope_id);
                                }}
                                title="Edit"
                                className="p-1 text-slate-600 hover:text-emerald-700 cursor-pointer"
                              >
                                <Pencil className="w-4 h-4" />
                              </button>
                              <button type="button" onClick={() => void handleDeleteAssignment(a.id)} title="Delete" className="p-1 text-rose-500 hover:text-rose-700 cursor-pointer">
                                <Trash2 className="w-4 h-4" />
                              </button>
                            </div>
                          </td>
                        </tr>
                      ))
                    )}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </div>

        <div className="px-6 py-3 border-t border-slate-200 flex justify-end bg-slate-50">
          <button type="button" onClick={onClose} className="px-4 py-1.5 text-sm font-semibold rounded-lg border border-slate-300 bg-white text-slate-700 hover:bg-slate-100 cursor-pointer">
            Close
          </button>
        </div>
      </div>

      {/* Nested Modal: Edit Keywords (with JSON Export / Import + Content Max Line) */}
      {editingProfile && (
        <div className="fixed inset-0 z-60 flex items-center justify-center bg-slate-900/55 p-4">
          <div className="bg-white rounded-xl shadow-2xl border border-slate-200 w-full max-w-6xl max-h-[85vh] flex flex-col overflow-hidden">
            <div className="flex items-center justify-between px-6 py-3.5 border-b border-slate-200">
              <h3 className="text-base font-bold text-slate-800">Edit Keywords — {editingProfile.name}</h3>
              <button type="button" onClick={() => setEditingProfile(null)} className="p-1 text-slate-400 hover:text-slate-700 cursor-pointer">
                <X className="w-5 h-5" />
              </button>
            </div>

            <div className="px-6 py-3 border-b border-slate-200 flex flex-wrap items-center justify-between gap-3 bg-slate-50/70">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() =>
                    setEditItems((prev) => [
                      ...prev,
                      {
                        keyword: `keyword${prev.length + 1}`,
                        label: '',
                        format: 'TEXT',
                        width_px: 120,
                        align: 'LEFT',
                        order: prev.length,
                        visible: true,
                        sortable: true,
                        searchable: false,
                      },
                    ])
                  }
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 bg-emerald-600 hover:bg-emerald-500 text-white rounded-lg text-xs font-semibold cursor-pointer"
                >
                  <Plus className="w-3.5 h-3.5" /> Add Keyword
                </button>
                <button
                  type="button"
                  onClick={handleExportJson}
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 border border-slate-300 bg-white hover:bg-slate-100 text-slate-700 rounded-lg text-xs font-semibold cursor-pointer"
                >
                  <Download className="w-3.5 h-3.5" /> Export
                </button>
                <input
                  ref={importInputRef}
                  type="file"
                  accept=".json,application/json"
                  className="hidden"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    if (file) handleImportJsonFile(file);
                    e.target.value = '';
                  }}
                />
                <button
                  type="button"
                  onClick={() => importInputRef.current?.click()}
                  className="inline-flex items-center gap-1.5 px-3 py-1.5 border border-slate-300 bg-white hover:bg-slate-100 text-slate-700 rounded-lg text-xs font-semibold cursor-pointer"
                >
                  <Upload className="w-3.5 h-3.5" /> Import
                </button>
              </div>
              <div className="flex items-center gap-2 text-xs">
                <span className="font-semibold text-slate-600">Content Max Line</span>
                <input
                  type="number"
                  min={1}
                  max={50}
                  value={editMaxLine}
                  onChange={(e) => setEditMaxLine(Math.max(1, Math.min(50, Number(e.target.value) || 8)))}
                  className="w-16 px-2 py-1 border border-slate-300 rounded-lg bg-white text-center"
                />
              </div>
            </div>

            <div className="flex-1 overflow-auto p-6">
              <table className="w-full text-xs">
                <thead>
                  <tr className="text-left text-slate-600 border-b border-slate-200">
                    <th className="pb-2 pr-2">Keyword *</th>
                    <th className="pb-2 pr-2">Label *</th>
                    <th className="pb-2 pr-2">Format</th>
                    <th className="pb-2 pr-2 w-24">Width (px)</th>
                    <th className="pb-2 pr-2 w-24">Align</th>
                    <th className="pb-2 pr-2 w-16">Order</th>
                    <th className="pb-2 text-center w-14">Visible</th>
                    <th className="pb-2 text-center w-14">Sort</th>
                    <th className="pb-2 text-center w-14">Search</th>
                    <th className="pb-2 w-8" />
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-100">
                  {editItems.map((item, idx) => (
                    <tr key={idx}>
                      <td className="py-2 pr-2">
                        <input
                          list="bpmp-standard-keywords"
                          value={item.keyword}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, keyword: e.target.value } : r)))
                          }
                          className="w-full px-2.5 py-1.5 border border-slate-300 rounded-lg font-mono"
                        />
                      </td>
                      <td className="py-2 pr-2">
                        <input
                          value={item.label}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, label: e.target.value } : r)))
                          }
                          placeholder="Nhãn hiển thị"
                          className="w-full px-2.5 py-1.5 border border-slate-300 rounded-lg"
                        />
                      </td>
                      <td className="py-2 pr-2">
                        <select
                          value={item.format}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, format: e.target.value } : r)))
                          }
                          className="w-full px-2 py-1.5 border border-slate-300 rounded-lg bg-white"
                        >
                          {FORMAT_OPTIONS.map((opt) => (
                            <option key={opt.value} value={opt.value}>{opt.label}</option>
                          ))}
                        </select>
                      </td>
                      <td className="py-2 pr-2">
                        <input
                          type="number"
                          min={40}
                          max={800}
                          value={item.width_px}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, width_px: Number(e.target.value) || 120 } : r)))
                          }
                          className="w-full px-2 py-1.5 border border-slate-300 rounded-lg"
                        />
                      </td>
                      <td className="py-2 pr-2">
                        <select
                          value={item.align}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, align: e.target.value } : r)))
                          }
                          className="w-full px-2 py-1.5 border border-slate-300 rounded-lg bg-white"
                        >
                          <option value="LEFT">Left</option>
                          <option value="CENTER">Center</option>
                          <option value="RIGHT">Right</option>
                        </select>
                      </td>
                      <td className="py-2 pr-2">
                        <input
                          type="number"
                          min={0}
                          value={item.order}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, order: Number(e.target.value) || 0 } : r)))
                          }
                          className="w-full px-2 py-1.5 border border-slate-300 rounded-lg"
                        />
                      </td>
                      <td className="py-2 text-center">
                        <input
                          type="checkbox"
                          checked={item.visible}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, visible: e.target.checked } : r)))
                          }
                        />
                      </td>
                      <td className="py-2 text-center">
                        <input
                          type="checkbox"
                          checked={item.sortable}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, sortable: e.target.checked } : r)))
                          }
                        />
                      </td>
                      <td className="py-2 text-center">
                        <input
                          type="checkbox"
                          checked={item.searchable}
                          onChange={(e) =>
                            setEditItems((prev) => prev.map((r, i) => (i === idx ? { ...r, searchable: e.target.checked } : r)))
                          }
                        />
                      </td>
                      <td className="py-2 text-right">
                        <button
                          type="button"
                          onClick={() => setEditItems((prev) => prev.filter((_, i) => i !== idx))}
                          className="p-1 text-rose-500 hover:text-rose-700 cursor-pointer"
                        >
                          <Trash2 className="w-4 h-4" />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              <datalist id="bpmp-standard-keywords">
                {STANDARD_KEYWORDS.map((k) => (
                  <option key={k} value={k} />
                ))}
              </datalist>
            </div>

            <div className="px-6 py-3 border-t border-slate-200 flex justify-end gap-2 bg-slate-50">
              <button type="button" onClick={() => setEditingProfile(null)} className="px-4 py-1.5 text-xs font-semibold rounded-lg border border-slate-300 bg-white text-slate-700 cursor-pointer">
                Cancel
              </button>
              <button
                type="button"
                disabled={savingKeywords}
                onClick={() => void handleSaveKeywords()}
                className="px-4 py-1.5 text-xs font-semibold rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-50 text-white cursor-pointer"
              >
                {savingKeywords ? 'Đang lưu...' : 'Save Keywords'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
