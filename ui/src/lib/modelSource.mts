/**
 * Where a model comes from, as a person reads it: the service that provides it
 * (the engine's `provided_by`, e.g. "Linggen Cloud") when there is one, else
 * the provider it is reached through. Linggen Cloud speaks the OpenAI wire,
 * but "openai" is how, not who. Every model row, picker and `/models` line
 * names a model's source through this one function.
 */
export function modelSource(m: { provider: string; provided_by?: string | null }): string {
  return m.provided_by || m.provider;
}
