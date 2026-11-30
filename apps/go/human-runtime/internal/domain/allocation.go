package domain

import (
	"errors"
	"fmt"
	"sort"
	"strings"
	"time"
)

type AllocationStatus string

const (
	AllocationActive   AllocationStatus = "ACTIVE"
	AllocationDeactive AllocationStatus = "DEACTIVE"
)

type CutOffDayType string

const (
	CutOffEveryday   CutOffDayType = "EVERYDAY"
	CutOffWorkingDay CutOffDayType = "WORKING_DAY"
	CutOffWeekend    CutOffDayType = "WEEKEND"
)

type AllocationAction string

const (
	AllocationActionAutoAssign   AllocationAction = "AUTO_ASSIGN"
	AllocationActionManualAssign AllocationAction = "MANUAL_ASSIGN"
	AllocationActionUnassign     AllocationAction = "UNASSIGN"
	AllocationActionLateRetry    AllocationAction = "LATE_RETRY"
)

type AllocationOutcome string

const (
	AllocationOutcomeSuccess AllocationOutcome = "SUCCESS"
	AllocationOutcomeFailed  AllocationOutcome = "FAILED"
	AllocationOutcomeLate    AllocationOutcome = "ALLOCATION_LATE"
)

type AllocationGroup struct {
	TenantID             string
	ID                   string
	GroupCode            string
	Name                 string
	ActiveStatus         AllocationStatus
	LimitCheck           bool
	ResetCounterByDay    bool
	TimeResetCounter     string // HH:MM:SS in Timezone
	Timezone             string
	LastCounterResetDate string // YYYY-MM-DD
	RowVersion           int64
	CreatedAt            time.Time
	CreatedBy            string
	UpdatedAt            time.Time
	UpdatedBy            string
	IsDeleted            bool
}

func (g AllocationGroup) Validate() error {
	if strings.TrimSpace(g.TenantID) == "" {
		return errors.New("tenant_id is required")
	}
	if strings.TrimSpace(g.GroupCode) == "" {
		return errors.New("group_code is required")
	}
	if strings.TrimSpace(g.Name) == "" {
		return errors.New("name is required")
	}
	if g.ActiveStatus != AllocationActive && g.ActiveStatus != AllocationDeactive {
		return fmt.Errorf("invalid active_status: %q", g.ActiveStatus)
	}
	if g.Timezone != "" {
		if _, err := time.LoadLocation(g.Timezone); err != nil {
			return fmt.Errorf("invalid timezone %q: %w", g.Timezone, err)
		}
	}
	if g.TimeResetCounter != "" {
		if _, err := parseClockTime(g.TimeResetCounter); err != nil {
			return fmt.Errorf("invalid time_reset_counter %q: %w", g.TimeResetCounter, err)
		}
	}
	return nil
}

func (g AllocationGroup) Location() *time.Location {
	if g.Timezone == "" {
		return time.UTC
	}
	loc, err := time.LoadLocation(g.Timezone)
	if err != nil {
		return time.UTC
	}
	return loc
}

type AllocationScope struct {
	TenantID          string
	ID                string
	AllocationGroupID string
	WorkflowType      string
	QueueCode         string
	ActiveStatus      AllocationStatus
	RowVersion        int64
}

type AllocationUser struct {
	TenantID          string
	ID                string
	AllocationGroupID string
	ActorID           string
	SourceGroupCode   string
	ActiveStatus      AllocationStatus
	AutoActiveAt      *time.Time
	AutoDeactiveAt    *time.Time
	LimitCase         *int
	TotalCount        int
	LastAssignedAt    *time.Time
	RowVersion        int64
}

func (u AllocationUser) IsEligible(limitCheck bool) bool {
	if u.ActiveStatus != AllocationActive {
		return false
	}
	if limitCheck && u.LimitCase != nil && u.TotalCount >= *u.LimitCase {
		return false
	}
	return true
}

type CutOffRule struct {
	TenantID          string
	ID                string
	AllocationGroupID string
	ActiveStatus      AllocationStatus
	DayType           CutOffDayType
	SpecificDate      string // YYYY-MM-DD (optional)
	ActiveTime        string // HH:MM or HH:MM:SS
	DeactiveTime      string // HH:MM or HH:MM:SS
	RowVersion        int64
}

func (r CutOffRule) Validate() error {
	if r.ActiveStatus != AllocationActive && r.ActiveStatus != AllocationDeactive {
		return fmt.Errorf("invalid cutoff active_status: %q", r.ActiveStatus)
	}
	if r.SpecificDate == "" && r.DayType == "" {
		return errors.New("cutoff rule requires either specific_date or day_type")
	}
	if r.SpecificDate != "" {
		if _, err := time.Parse("2006-01-02", r.SpecificDate); err != nil {
			return fmt.Errorf("invalid specific_date %q: %w", r.SpecificDate, err)
		}
	}
	if r.DayType != "" && r.DayType != CutOffEveryday && r.DayType != CutOffWorkingDay && r.DayType != CutOffWeekend {
		return fmt.Errorf("invalid day_type: %q", r.DayType)
	}
	startSec, err := parseClockTime(r.ActiveTime)
	if err != nil {
		return fmt.Errorf("invalid active_time: %w", err)
	}
	endSec, err := parseClockTime(r.DeactiveTime)
	if err != nil {
		return fmt.Errorf("invalid deactive_time: %w", err)
	}
	if startSec >= endSec {
		return errors.New("active_time must be earlier than deactive_time")
	}
	return nil
}

type AllocationGroupRole struct {
	TenantID          string
	AllocationGroupID string
	SubjectType       string // USER | GROUP
	SubjectID         string
	Role              string // LEADER | VIEWER
}

type AllocationLateItem struct {
	TenantID          string
	ID                string
	AllocationGroupID string
	ApplicationID     string
	WorkItemID        string
	PreAssignee       string
	Status            string
	Attempts          int
	NextAttemptAt     time.Time
	LeaseOwner        string
	LeaseUntil        *time.Time
	LastError         string
	CreatedAt         time.Time
	UpdatedAt         time.Time
}

type AllocationHistoryEntry struct {
	TenantID          string
	ID                string
	AllocationGroupID string
	ApplicationID     string
	WorkItemID        string
	AssignedActorID   string
	Action            AllocationAction
	Status            AllocationOutcome
	Reason            string
	ProcessedBy       string
	CorrelationID     string
	CreatedAt         time.Time
}

// EvaluateCutoff returns true if `now` falls within an active cutoff window.
// Rules with specific_date matching today (in `loc`) take precedence over day_type rules.
// If there are no active rules configured, allocation is allowed by default.
func EvaluateCutoff(rules []CutOffRule, now time.Time, loc *time.Location) bool {
	if loc == nil {
		loc = time.UTC
	}
	localNow := now.In(loc)
	today := localNow.Format("2006-01-02")
	nowSec := localNow.Hour()*3600 + localNow.Minute()*60 + localNow.Second()
	weekday := localNow.Weekday()
	isWeekend := weekday == time.Saturday || weekday == time.Sunday

	var activeRules []CutOffRule
	for _, r := range rules {
		if r.ActiveStatus == AllocationActive {
			activeRules = append(activeRules, r)
		}
	}
	if len(activeRules) == 0 {
		return true
	}

	var dateRules []CutOffRule
	for _, r := range activeRules {
		if r.SpecificDate == today {
			dateRules = append(dateRules, r)
		}
	}
	if len(dateRules) > 0 {
		return matchesAnyWindow(dateRules, nowSec)
	}

	var dayRules []CutOffRule
	for _, r := range activeRules {
		if r.SpecificDate != "" {
			continue
		}
		switch r.DayType {
		case CutOffEveryday:
			dayRules = append(dayRules, r)
		case CutOffWorkingDay:
			if !isWeekend {
				dayRules = append(dayRules, r)
			}
		case CutOffWeekend:
			if isWeekend {
				dayRules = append(dayRules, r)
			}
		}
	}
	if len(dayRules) == 0 {
		return false
	}
	return matchesAnyWindow(dayRules, nowSec)
}

func matchesAnyWindow(rules []CutOffRule, nowSec int) bool {
	for _, r := range rules {
		startSec, err1 := parseClockTime(r.ActiveTime)
		endSec, err2 := parseClockTime(r.DeactiveTime)
		if err1 != nil || err2 != nil {
			continue
		}
		if nowSec >= startSec && nowSec < endSec {
			return true
		}
	}
	return false
}

// SelectAssignee picks the target AllocationUser according to Confluence allocation rules:
// 1. Group must be ACTIVE.
// 2. If preAssignee is provided and eligible, assign directly to preAssignee.
// 3. Otherwise fallback to Round-Robin: ACTIVE users within limit_case, sorted by
//    total_count ASC, last_assigned_at ASC (nil first), actor_id ASC.
func SelectAssignee(group AllocationGroup, users []AllocationUser, preAssignee string) (selected *AllocationUser, fallbackUsed bool, reason string) {
	if group.ActiveStatus != AllocationActive || group.IsDeleted {
		return nil, false, "allocation group is inactive"
	}

	pre := strings.TrimSpace(preAssignee)
	if pre != "" {
		for i := range users {
			if users[i].ActorID == pre && users[i].IsEligible(group.LimitCheck) {
				u := users[i]
				return &u, false, "assigned to preAssignee"
			}
		}
		fallbackUsed = true
	}

	candidates := make([]AllocationUser, 0, len(users))
	for _, u := range users {
		if u.IsEligible(group.LimitCheck) {
			candidates = append(candidates, u)
		}
	}
	if len(candidates) == 0 {
		return nil, fallbackUsed, "no eligible active user available"
	}

	sort.Slice(candidates, func(i, j int) bool {
		if candidates[i].TotalCount != candidates[j].TotalCount {
			return candidates[i].TotalCount < candidates[j].TotalCount
		}
		ti, tj := candidates[i].LastAssignedAt, candidates[j].LastAssignedAt
		switch {
		case ti == nil && tj != nil:
			return true
		case ti != nil && tj == nil:
			return false
		case ti != nil && tj != nil && !ti.Equal(*tj):
			return ti.Before(*tj)
		}
		return candidates[i].ActorID < candidates[j].ActorID
	})

	chosen := candidates[0]
	if fallbackUsed {
		return &chosen, true, "preAssignee unavailable; assigned via round-robin"
	}
	return &chosen, false, "assigned via round-robin"
}

// ComputeScheduledStatus determines whether an AllocationUser's status should flip at `now`
// based on auto_active_at and auto_deactive_at.
func ComputeScheduledStatus(user AllocationUser, now time.Time) (AllocationStatus, bool) {
	activeDue := user.AutoActiveAt != nil && !now.Before(*user.AutoActiveAt)
	deactiveDue := user.AutoDeactiveAt != nil && !now.Before(*user.AutoDeactiveAt)

	switch {
	case activeDue && deactiveDue:
		if user.AutoDeactiveAt.After(*user.AutoActiveAt) {
			return AllocationDeactive, user.ActiveStatus != AllocationDeactive
		}
		return AllocationActive, user.ActiveStatus != AllocationActive
	case deactiveDue:
		return AllocationDeactive, user.ActiveStatus != AllocationDeactive
	case activeDue:
		return AllocationActive, user.ActiveStatus != AllocationActive
	default:
		return user.ActiveStatus, false
	}
}

func parseClockTime(raw string) (int, error) {
	trimmed := strings.TrimSpace(raw)
	for _, layout := range []string{"15:04:05", "15:04"} {
		if t, err := time.Parse(layout, trimmed); err == nil {
			return t.Hour()*3600 + t.Minute()*60 + t.Second(), nil
		}
	}
	return 0, fmt.Errorf("expected HH:MM or HH:MM:SS, got %q", raw)
}
