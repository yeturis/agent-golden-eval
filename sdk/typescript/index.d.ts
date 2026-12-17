export declare class GoldenEval {
  constructor(executable?: string);
  init(agentId: string, options?: { endpoint?: string; serviceName?: string; store?: string; output?: string }): Record<string, unknown>;
  health(url?: string): Record<string, unknown>;
  evaluate(store: string, kit?: string, judgeCommand?: string): unknown[];
  ingest(input: string, store: string, kit?: string): string;
  bundle(store: string, kit?: string): Record<string, unknown>;
  cluster(store: string, kit?: string): unknown[];
  snapshot(store: string, kit?: string): string;
  daily(store: string, kit?: string): Record<string, unknown>;
  graduate(store: string, kit?: string): Record<string, unknown>;
  exportDag(store: string, kit?: string): string;
  purge(store: string, beforeDays?: number): string;
  benchmark(cases?: number): Record<string, unknown>;
}
