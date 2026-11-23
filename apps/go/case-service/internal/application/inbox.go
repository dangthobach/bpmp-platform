package application

import (
	"time"

	"github.com/google/uuid"
)

// InboxEvent identifies one source event and its exact received payload.
// A consumer must verify the source and tenant before applying business effects.
type InboxEvent struct {
	TenantID  uuid.UUID
	Source    string
	EventID   string
	Payload   []byte
	AppliedAt time.Time
}
