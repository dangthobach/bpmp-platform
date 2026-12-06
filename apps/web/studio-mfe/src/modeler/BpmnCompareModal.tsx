import React, { useEffect, useMemo, useState } from 'react';
import { GitCompare, X, FileCode, Layers } from 'lucide-react';
import { compareBpmnXml } from './bpmnDiffEngine';

export interface ComparableBpmnSource {
  id: string;
  label: string;
  xml?: string;
  loadXml?: () => Promise<string>;
}

interface BpmnCompareModalProps {
  open: boolean;
  title?: string;
  sources: ComparableBpmnSource[];
  initialLeftId?: string;
  initialRightId?: string;
  onClose: () => void;
}

export const BpmnCompareModal: React.FC<BpmnCompareModalProps> = ({
  open,
  title = 'So sánh BPMN Model / Phiên bản',
  sources,
  initialLeftId,
  initialRightId,
  onClose,
}) => {
  const [leftId, setLeftId] = useState(initialLeftId || sources[0]?.id || '');
  const [rightId, setRightId] = useState(initialRightId || sources[1]?.id || sources[0]?.id || '');
  const [leftXml, setLeftXml] = useState('');
  const [rightXml, setRightXml] = useState('');
  const [loading, setLoading] = useState(false);
  const [tab, setTab] = useState<'structural' | 'xml'>('structural');
  const [onlyChanges, setOnlyChanges] = useState(true);

  useEffect(() => {
    if (!open) return;
    if (initialLeftId) setLeftId(initialLeftId);
    else if (sources[0]?.id) setLeftId(sources[0].id);
    if (initialRightId) setRightId(initialRightId);
    else if (sources[1]?.id) setRightId(sources[1].id);
    else if (sources[0]?.id) setRightId(sources[0].id);
  }, [open, initialLeftId, initialRightId, sources]);

  useEffect(() => {
    if (!open) return;
    let active = true;
    const loadBoth = async () => {
      setLoading(true);
      try {
        const leftSrc = sources.find((s) => s.id === leftId);
        const rightSrc = sources.find((s) => s.id === rightId);
        const [lXml, rXml] = await Promise.all([
          leftSrc?.xml !== undefined ? Promise.resolve(leftSrc.xml) : leftSrc?.loadXml ? leftSrc.loadXml() : Promise.resolve(''),
          rightSrc?.xml !== undefined ? Promise.resolve(rightSrc.xml) : rightSrc?.loadXml ? rightSrc.loadXml() : Promise.resolve(''),
        ]);
        if (active) {
          setLeftXml(lXml);
          setRightXml(rXml);
        }
      } finally {
        if (active) setLoading(false);
      }
    };
    void loadBoth();
    return () => {
      active = false;
    };
  }, [open, leftId, rightId, sources]);

  const diff = useMemo(() => compareBpmnXml(leftXml, rightXml), [leftXml, rightXml]);

  if (!open) return null;

  const visibleNodes = onlyChanges ? diff.nodes.filter((n) => n.status !== 'UNCHANGED') : diff.nodes;
  const visibleEdges = onlyChanges ? diff.edges.filter((e) => e.status !== 'UNCHANGED') : diff.edges;

  const badgeClass = (status: string) => {
    switch (status) {
      case 'ADDED':
        return 'bg-emerald-100 text-emerald-700 border-emerald-200';
      case 'REMOVED':
        return 'bg-rose-100 text-rose-700 border-rose-200';
      case 'MODIFIED':
        return 'bg-amber-100 text-amber-700 border-amber-200';
      default:
        return 'bg-slate-100 text-slate-600 border-slate-200';
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/50 backdrop-blur-xs p-4">
      <div className="bg-white rounded-xl shadow-2xl border border-slate-200 w-full max-w-5xl max-h-[88vh] flex flex-col overflow-hidden">
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-slate-200 bg-slate-50">
          <div className="flex items-center gap-2">
            <GitCompare className="w-5 h-5 text-emerald-600" />
            <h3 className="text-base font-bold text-slate-800">{title}</h3>
          </div>
          <button type="button" onClick={onClose} className="p-1.5 rounded-lg hover:bg-slate-200 text-slate-500">
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="px-5 py-3 border-b border-slate-200 grid grid-cols-1 md:grid-cols-2 gap-3 bg-white">
          <div>
            <label className="block text-xs font-semibold text-slate-500 mb-1">Nguồn gốc (Base / Trái)</label>
            <select
              value={leftId}
              onChange={(e) => setLeftId(e.target.value)}
              className="w-full px-3 py-1.5 text-sm border border-slate-300 rounded-lg bg-white text-slate-800"
            >
              {sources.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.label}
                </option>
              ))}
            </select>
          </div>
          <div>
            <label className="block text-xs font-semibold text-slate-500 mb-1">Đối chiếu (Target / Phải)</label>
            <select
              value={rightId}
              onChange={(e) => setRightId(e.target.value)}
              className="w-full px-3 py-1.5 text-sm border border-slate-300 rounded-lg bg-white text-slate-800"
            >
              {sources.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.label}
                </option>
              ))}
            </select>
          </div>
        </div>

        <div className="px-5 py-2.5 border-b border-slate-200 flex flex-wrap items-center justify-between gap-2 bg-slate-50/70">
          <div className="flex items-center gap-2 text-xs">
            <span className="px-2 py-0.5 rounded-full bg-emerald-100 text-emerald-700 font-semibold">
              +{diff.summary.nodesAdded} Nodes / +{diff.summary.edgesAdded} Flows
            </span>
            <span className="px-2 py-0.5 rounded-full bg-amber-100 text-amber-700 font-semibold">
              ~{diff.summary.nodesModified} Nodes / ~{diff.summary.edgesModified} Flows
            </span>
            <span className="px-2 py-0.5 rounded-full bg-rose-100 text-rose-700 font-semibold">
              -{diff.summary.nodesRemoved} Nodes / -{diff.summary.edgesRemoved} Flows
            </span>
          </div>
          <div className="flex items-center gap-2">
            {tab === 'structural' && (
              <label className="flex items-center gap-1.5 text-xs text-slate-600 cursor-pointer">
                <input
                  type="checkbox"
                  checked={onlyChanges}
                  onChange={(e) => setOnlyChanges(e.target.checked)}
                />
                Chỉ hiện thay đổi
              </label>
            )}
            <div className="inline-flex rounded-lg border border-slate-200 bg-white p-0.5 text-xs">
              <button
                type="button"
                onClick={() => setTab('structural')}
                className={`px-2.5 py-1 rounded-md flex items-center gap-1 font-medium ${tab === 'structural' ? 'bg-emerald-600 text-white' : 'text-slate-600'}`}
              >
                <Layers className="w-3.5 h-3.5" /> Cấu trúc BPMN
              </button>
              <button
                type="button"
                onClick={() => setTab('xml')}
                className={`px-2.5 py-1 rounded-md flex items-center gap-1 font-medium ${tab === 'xml' ? 'bg-emerald-600 text-white' : 'text-slate-600'}`}
              >
                <FileCode className="w-3.5 h-3.5" /> XML Diff
              </button>
            </div>
          </div>
        </div>

        <div className="flex-1 overflow-auto p-5">
          {loading ? (
            <div className="py-12 text-center text-sm text-slate-500">Đang tải dữ liệu BPMN để so sánh...</div>
          ) : tab === 'structural' ? (
            <div className="space-y-5">
              <div>
                <h4 className="text-xs font-bold uppercase tracking-wider text-slate-500 mb-2">
                  Flow Nodes ({visibleNodes.length})
                </h4>
                {visibleNodes.length === 0 ? (
                  <p className="text-xs text-slate-400 italic">Không có khác biệt về Node.</p>
                ) : (
                  <div className="border border-slate-200 rounded-lg divide-y divide-slate-100">
                    {visibleNodes.map((n) => (
                      <div key={n.id} className="p-3 text-xs">
                        <div className="flex items-center justify-between gap-2">
                          <div className="font-semibold text-slate-800">
                            {n.name || n.id}{' '}
                            <span className="font-mono text-slate-400">({n.id} • {n.type})</span>
                          </div>
                          <span className={`px-2 py-0.5 rounded border text-[11px] font-semibold ${badgeClass(n.status)}`}>
                            {n.status}
                          </span>
                        </div>
                        {n.changes.length > 0 && (
                          <div className="mt-2 space-y-1 pl-3 border-l-2 border-amber-300">
                            {n.changes.map((c) => (
                              <div key={c.field} className="font-mono text-[11px]">
                                <span className="text-slate-600 font-semibold">{c.field}:</span>{' '}
                                <span className="text-rose-600 line-through">{c.before || '(trống)'}</span>{' '}
                                → <span className="text-emerald-700">{c.after || '(trống)'}</span>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div>
                <h4 className="text-xs font-bold uppercase tracking-wider text-slate-500 mb-2">
                  Sequence Flows ({visibleEdges.length})
                </h4>
                {visibleEdges.length === 0 ? (
                  <p className="text-xs text-slate-400 italic">Không có khác biệt về Sequence Flow.</p>
                ) : (
                  <div className="border border-slate-200 rounded-lg divide-y divide-slate-100">
                    {visibleEdges.map((e) => (
                      <div key={e.id} className="p-3 text-xs">
                        <div className="flex items-center justify-between gap-2">
                          <div className="font-mono text-slate-800">
                            {e.id}: {e.source} → {e.target} {e.label ? `(${e.label})` : ''}
                          </div>
                          <span className={`px-2 py-0.5 rounded border text-[11px] font-semibold ${badgeClass(e.status)}`}>
                            {e.status}
                          </span>
                        </div>
                        {e.changes.length > 0 && (
                          <div className="mt-2 space-y-1 pl-3 border-l-2 border-amber-300">
                            {e.changes.map((c) => (
                              <div key={c.field} className="font-mono text-[11px]">
                                <span className="text-slate-600 font-semibold">{c.field}:</span>{' '}
                                <span className="text-rose-600 line-through">{c.before || '(trống)'}</span>{' '}
                                → <span className="text-emerald-700">{c.after || '(trống)'}</span>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          ) : (
            <div className="font-mono text-xs border border-slate-200 rounded-lg overflow-hidden bg-slate-950 text-slate-100">
              {diff.xmlDiff.map((line, idx) => (
                <div
                  key={idx}
                  className={`px-3 py-0.5 whitespace-pre-wrap break-all ${
                    line.type === 'add'
                      ? 'bg-emerald-950/70 text-emerald-300'
                      : line.type === 'remove'
                        ? 'bg-rose-950/70 text-rose-300'
                        : 'text-slate-300'
                  }`}
                >
                  <span className="inline-block w-8 text-slate-500 select-none">
                    {line.type === 'add' ? '+' : line.type === 'remove' ? '-' : ' '}
                  </span>
                  {line.text}
                </div>
              ))}
            </div>
          )}
        </div>

        <div className="px-5 py-3 border-t border-slate-200 flex justify-end bg-slate-50">
          <button
            type="button"
            onClick={onClose}
            className="px-4 py-1.5 text-sm font-semibold rounded-lg border border-slate-300 bg-white text-slate-700 hover:bg-slate-100"
          >
            Đóng
          </button>
        </div>
      </div>
    </div>
  );
};
