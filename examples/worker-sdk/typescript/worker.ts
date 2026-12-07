/**
 * Lightweight TypeScript Worker SDK for BPMP external tasks
 * (`bpmp:taskDefinition@type`, `zeebe:taskDefinition@type`, or `camunda:topic`).
 */

export interface BpmpJob {
  job_id: string;
  instance_id: string;
  node_id: string;
  task_type: string;
  variables: Record<string, unknown>;
  retries: number;
}

export type JobHandler = (job: BpmpJob) => Promise<Record<string, unknown>>;

export class BpmpWorkerClient {
  constructor(
    private readonly baseUrl: string,
    private readonly workerId: string,
    private readonly fetchImpl: typeof fetch = fetch,
  ) {}

  async pollAndExecute(taskType: string, maxJobs: number, handler: JobHandler): Promise<number> {
    const res = await this.fetchImpl(`${this.baseUrl}/v1/management/jobs/activate`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ worker_id: this.workerId, task_type: taskType, max_jobs: maxJobs }),
    });
    if (!res.ok) throw new Error(`Activate jobs failed: HTTP ${res.status}`);
    const payload = (await res.json()) as { jobs?: BpmpJob[] };
    let completed = 0;

    for (const job of payload.jobs ?? []) {
      try {
        const outputs = await handler(job);
        const done = await this.fetchImpl(`${this.baseUrl}/v1/management/jobs/${job.job_id}/complete`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ worker_id: this.workerId, variables: outputs }),
        });
        if (!done.ok) throw new Error(`Complete job ${job.job_id} failed: HTTP ${done.status}`);
        completed += 1;
      } catch (err) {
        await this.fetchImpl(`${this.baseUrl}/v1/management/jobs/${job.job_id}/fail`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            worker_id: this.workerId,
            error: err instanceof Error ? err.message : String(err),
            retries: Math.max(0, job.retries - 1),
          }),
        });
      }
    }
    return completed;
  }
}
