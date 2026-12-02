import React from 'react';
import { Brain, Star } from 'lucide-react';
import { cn } from '../lib/cn';
import { modelSource } from '../lib/modelSource.mts';
import { SkeletonRows } from './Skeleton';
import { EFFORT_WORD } from '../lib/effortChip.mts';
import { W } from '../lib/modelsWords.mts';
import type { AgentInfo, ModelInfo, OllamaPsResponse } from '../types';

export const ModelsCard: React.FC<{
  models: ModelInfo[];
  /** The model list has arrived — until then a shimmer. */
  loaded: boolean;
  agents: AgentInfo[];
  ollamaStatus: OllamaPsResponse | null;
  activeModelId?: string;
  defaultModels?: string[];
  onToggleDefault?: (modelId: string) => void;
  onOpenModels: () => void;
}> = ({ models, loaded, ollamaStatus, activeModelId, defaultModels = [], onToggleDefault, onOpenModels }) => {
  const scrollContainerRef = React.useRef<HTMLDivElement>(null);

  // Scroll to the default (starred) model once, when it is first known
  const scrolledRef = React.useRef(false);
  const hasDefault = defaultModels.length > 0;
  React.useEffect(() => {
    if (scrolledRef.current || !scrollContainerRef.current || !hasDefault) return;
    scrolledRef.current = true;
    const el = scrollContainerRef.current.querySelector('[data-default-model]');
    if (el) el.scrollIntoView({ block: 'center', behavior: 'smooth' });
  }, [hasDefault, loaded]);

  if (!loaded) return <SkeletonRows rows={2} rowClass="h-14 rounded-lg" className="px-3 py-2" testId="models-loading" />;
  return (
    <div ref={scrollContainerRef} className="px-3 py-2 space-y-2 max-h-48 overflow-y-auto">
      {models.map((m) => {
        const isActive = ollamaStatus?.models?.some((om) => om.name.includes(m.model) || m.model.includes(om.name));
        const activeInfo = ollamaStatus?.models?.find((om) => om.name.includes(m.model) || m.model.includes(om.name));
        const isStarred = defaultModels[0] === m.id;
        // Show token rate on the model currently generating, not just any Ollama model
        const isGeneratingModel = activeModelId
          ? (m.id.toLowerCase() === activeModelId.toLowerCase() || m.model.toLowerCase() === activeModelId.toLowerCase())
          : false;
        return (
          <div key={m.id} {...(isStarred ? { 'data-default-model': '' } : {})} className={cn(
            'rounded-lg border bg-slate-50/50 dark:bg-white/[0.02] p-2.5 space-y-1.5',
            isStarred ? 'border-amber-300/60 dark:border-amber-700/40' : 'border-slate-100 dark:border-white/5'
          )}>
            {/* Model name + status */}
            <div className="flex items-center justify-between gap-1">
              <div className="flex items-center gap-1.5 min-w-0">
                <div className={cn('w-1.5 h-1.5 rounded-full shrink-0', (isActive || isGeneratingModel) ? 'bg-green-500 animate-pulse' : 'bg-slate-300 dark:bg-slate-600')} />
                <span className="font-mono font-bold text-[12px] truncate">{m.model || m.id}</span>
              </div>
              <div className="flex items-center gap-1.5 shrink-0">
                <span className="text-[8px] text-slate-400 uppercase tracking-wide">{modelSource(m)}</span>
                {onToggleDefault && (
                  <button
                    onClick={() => onToggleDefault(m.id)}
                    className={cn(
                      'p-0.5 transition-colors',
                      isStarred ? 'text-amber-500 hover:text-amber-600' : 'text-slate-300 hover:text-amber-500'
                    )}
                    title={isStarred ? 'Default model' : 'Make default'}
                    disabled={isStarred}
                  >
                    <Star size={11} fill={isStarred ? 'currentColor' : 'none'} />
                  </button>
                )}
              </div>
            </div>

            {m.effort?.length ? (
              <button type="button" onClick={onOpenModels} className="flex items-center gap-1.5 text-[10px] text-slate-400 hover:text-blue-500">
                <Brain size={9} className="text-purple-400 shrink-0" />
                <span>{W.thinking} {EFFORT_WORD[m.remembered_effort ?? m.effort[0]] ?? (m.remembered_effort ?? m.effort[0])}</span>
              </button>
            ) : null}

            {/* Ollama model stats (param size, quant, vram) */}
            {activeInfo && (
              <div className="flex items-center gap-3 text-[10px] text-slate-400 font-mono">
                <span>{activeInfo.details.parameter_size}</span>
                <span>{activeInfo.details.quantization_level}</span>
                <span>{(activeInfo.size_vram / 1024 / 1024 / 1024).toFixed(1)}GB</span>
              </div>
            )}
          </div>
        );
      })}
    </div>
  );
};
