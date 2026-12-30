INSERT INTO task_events (task_id, seq, operation, event_type, level, message, progress, occurred_at)
SELECT run.task_id, COALESCE((SELECT MAX(seq) FROM task_events WHERE task_id = run.task_id), 0) + 1,
       run.operation, 'failed', 'error',
       'Workflow queue retired during upgrade. Verify device state before retrying.',
       100, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
FROM task_runs AS run
WHERE run.source = 'integration_workflow' AND run.operation = 'tx_workflow'
  AND run.status IN ('queued', 'running') AND run.completed_at IS NULL;

UPDATE task_runs
SET status = 'failed', outcome = 'failed', success = 0, has_error = 1,
    summary = 'Workflow queue retired during upgrade. Verify device state before retrying.',
    result_summary_json = json_object('operation', operation, 'outcome', 'failed', 'success', json('false'),
        'summary', 'Workflow queue retired during upgrade. Verify device state before retrying.'),
    completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
WHERE source = 'integration_workflow' AND operation = 'tx_workflow'
  AND status IN ('queued', 'running') AND completed_at IS NULL;

DROP TRIGGER IF EXISTS withdraw_edited_workflow;
DROP TRIGGER IF EXISTS assign_workflow_identity;
DROP TRIGGER IF EXISTS preserve_workflow_identity;
DROP INDEX IF EXISTS idx_tx_workflow_id;
DROP TABLE IF EXISTS workflow_plans;
ALTER TABLE tx_workflow_templates DROP COLUMN publication_json;
ALTER TABLE tx_workflow_templates DROP COLUMN workflow_revision;
ALTER TABLE tx_workflow_templates DROP COLUMN workflow_id;
