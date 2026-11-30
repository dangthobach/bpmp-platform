BEGIN;

-- Slice 5: Extend Notification Service channels with MS_TEAMS per Confluence Foundation Services.

ALTER TABLE layouts
    DROP CONSTRAINT IF EXISTS layouts_channel_check,
    ADD CONSTRAINT layouts_channel_check
        CHECK (channel IN ('EMAIL', 'SMS', 'PUSH', 'IN_APP', 'ZNS', 'WEBHOOK', 'MS_TEAMS'));

ALTER TABLE template_variants
    DROP CONSTRAINT IF EXISTS template_variants_channel_check,
    ADD CONSTRAINT template_variants_channel_check
        CHECK (channel IN ('EMAIL', 'SMS', 'PUSH', 'IN_APP', 'ZNS', 'WEBHOOK', 'MS_TEAMS'));

COMMIT;
