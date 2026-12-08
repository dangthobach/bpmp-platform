package application

import (
	"context"
	"errors"
	"math"
	"time"
)

var (
	ErrInvalidEvent = errors.New("projection event is invalid")
	ErrSequenceGap  = errors.New("projection event sequence has a gap")
	ErrNotFound     = errors.New("projection read model was not found")
	ErrConflict     = errors.New("projection resource version conflicts")
)

type EventKind uint8

const (
	EventProgress EventKind = iota + 1
	EventStarted
	EventNodeActivated
	EventCompleted
	EventTerminatedForCompliance
)

type InstanceEvent struct {
	EventID                string
	TenantID               string
	ProjectID              string
	InstanceID             string
	WorkflowType           string
	WorkflowVersion        string
	Sequence               uint64
	OccurredAt             time.Time
	ConfigVersion          string
	PolicyVersion          string
	EventType              string
	ActorID                string
	ResourceBranchID       string
	ResourceBranchAncestry []string
	OrganizationVersion    uint64
	Kind                   EventKind
	NodeID                 string
}

func (e InstanceEvent) Validate() error {
	if e.EventID == "" || e.TenantID == "" || e.InstanceID == "" ||
		e.WorkflowType == "" || e.WorkflowVersion == "" || e.Sequence == 0 ||
		e.OccurredAt.IsZero() || e.ConfigVersion == "" || e.PolicyVersion == "" ||
		e.EventType == "" ||
		e.Kind < EventProgress || e.Kind > EventTerminatedForCompliance {
		return ErrInvalidEvent
	}
	if e.Kind == EventNodeActivated && e.NodeID == "" {
		return ErrInvalidEvent
	}
	if e.Kind != EventStarted && e.ResourceBranchID != "" {
		return ErrInvalidEvent
	}
	if len(e.ResourceBranchAncestry) > 0 && (e.ResourceBranchID == "" || e.ResourceBranchAncestry[len(e.ResourceBranchAncestry)-1] != e.ResourceBranchID || e.OrganizationVersion == 0) {
		return ErrInvalidEvent
	}
	if len(e.ResourceBranchAncestry) == 0 && e.OrganizationVersion != 0 {
		return ErrInvalidEvent
	}
	if e.OrganizationVersion > math.MaxInt64 {
		return ErrInvalidEvent
	}
	for _, branchID := range e.ResourceBranchAncestry {
		if branchID == "" {
			return ErrInvalidEvent
		}
	}
	return nil
}

type KafkaPosition struct {
	ConsumerName string
	Topic        string
	Partition    int32
	Offset       int64
}

func (p KafkaPosition) Validate() error {
	if p.ConsumerName == "" || p.Topic == "" || p.Partition < 0 || p.Offset < 0 {
		return ErrInvalidEvent
	}
	return nil
}

type Instance struct {
	TenantID          string
	InstanceID        string
	WorkflowType      string
	WorkflowVersion   string
	Status            string
	ActiveNodeID      string
	LastEventSequence uint64
	StartedAt         time.Time
	UpdatedAt         time.Time
	CompletedAt       *time.Time
	ConfigVersion     string
	PolicyVersion     string
	InitiatorActorID  string
	IsDeleted            bool
	Version              uint64
	RecordCode           string
	CustomAttributesJSON string
	ProjectID            string
}

type Cursor struct {
	UpdatedAt  time.Time
	InstanceID string
}

type ListFilter struct {
	TenantID       string
	Statuses       []string
	WorkflowType   string
	IncludeDeleted bool
	Limit          int
	After          *Cursor
}

type Store interface {
	Apply(context.Context, KafkaPosition, InstanceEvent) (bool, error)
	Get(context.Context, string, string) (Instance, error)
	List(context.Context, ListFilter) ([]Instance, error)
	QueryCompleted(context.Context, ProcessQuery) ([]CompletedProcess, error)
	QueryInstances(context.Context, ProcessQuery) ([]CompletedProcess, error)
}

type RuntimePolicy struct {
	ConfigVersion               string
	PolicyVersion               string
	ConsumeBatchSize            int
	RebuildBatchSize            int
	QueryDefaultPageSize        uint32
	QueryMaxPageSize            uint32
	RealtimePublishBatchSize    int
	CheckpointFlush             time.Duration
	MaxProjectionLag            time.Duration
	QueryMaxFilterDepth         uint32
	QueryMaxPredicates          uint32
	QueryMaxSortFields          uint32
	QueryMaxRelationJoins       uint32
	QueryMaxInValues            uint32
	QueryTimeout                time.Duration
	QueryMaxStringBytes         uint32
	QueryCursorSigningKeyID     string
	QueryAllCapability          string
	QueryOwnCapability          string
	QueryDiagnosticsCapability  string
	QueryMinRevokeEpoch         uint64
	QueryActorRevokeEpochs      map[string]uint64
	QueryMaxTokenAge            time.Duration
	QueryPDPResourceType        string
	QueryPDPAction              string
	QueryRevokeRetryAttempts    uint32
	QueryRevokeRetryBackoff     time.Duration
	QueryRevokeOperationTimeout time.Duration
}

type RuntimePolicyProvider interface {
	Policy(string) (RuntimePolicy, error)
}

type ExportRevocationChecker interface {
	Check(ctx context.Context, tenant, actor string, tokenEpoch uint64) error
}

type Service struct {
	store             Store
	policy            RuntimePolicyProvider
	authorizer        QueryAuthorizer
	revocationChecker ExportRevocationChecker
}

type ServiceOption func(*Service) error

func WithExportRevocationChecker(checker ExportRevocationChecker) ServiceOption {
	return func(service *Service) error {
		if checker == nil {
			return errors.New("projection export revocation checker is required")
		}
		service.revocationChecker = checker
		return nil
	}
}

func WithQueryAuthorizer(authorizer QueryAuthorizer) ServiceOption {
	return func(service *Service) error {
		if authorizer == nil {
			return errors.New("projection query authorizer is required")
		}
		service.authorizer = authorizer
		return nil
	}
}

func NewService(store Store, policy RuntimePolicyProvider, options ...ServiceOption) (*Service, error) {
	if store == nil || policy == nil {
		return nil, errors.New("projection store and runtime policy are required")
	}
	service := &Service{store: store, policy: policy, authorizer: denyQueryAuthorizer{}}
	for _, option := range options {
		if option == nil {
			return nil, errors.New("projection service option is invalid")
		}
		if err := option(service); err != nil {
			return nil, err
		}
	}
	return service, nil
}

func (s *Service) Apply(ctx context.Context, position KafkaPosition, event InstanceEvent) (bool, error) {
	if err := position.Validate(); err != nil {
		return false, err
	}
	if err := event.Validate(); err != nil {
		return false, err
	}
	return s.store.Apply(ctx, position, event)
}
