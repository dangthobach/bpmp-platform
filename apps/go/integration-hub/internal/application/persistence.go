package application

import "context"

type Persistence interface {
	LoadAll(ctx context.Context) ([]Endpoint, []Delivery, error)
	UpsertEndpoint(ctx context.Context, ep Endpoint) error
	UpsertDelivery(ctx context.Context, del Delivery) error
}

func (s *Service) SetPersistence(p Persistence) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.persistence = p
}

func (s *Service) Hydrate(ctx context.Context) error {
	s.mu.Lock()
	p := s.persistence
	s.mu.Unlock()
	if p == nil {
		return nil
	}
	endpoints, deliveries, err := p.LoadAll(ctx)
	if err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for i := range endpoints {
		ep := endpoints[i]
		cp := ep
		s.endpoints[ep.ID] = &cp
		s.circuits[ep.ID] = &circuitTracker{state: CircuitClosed}
		conc := ep.BulkheadMaxConcurrency
		if conc <= 0 {
			conc = 16
		}
		s.bulkheads[ep.ID] = make(chan struct{}, conc)
	}
	for i := range deliveries {
		d := deliveries[i]
		cp := d
		s.deliveries[d.ID] = &cp
	}
	if int64(len(endpoints)+len(deliveries)) >= s.seq {
		s.seq = int64(len(endpoints)+len(deliveries)) + 100
	}
	return nil
}

func (s *Service) persistEndpoint(ctx context.Context, ep Endpoint) error {
	if s.persistence == nil {
		return nil
	}
	return s.persistence.UpsertEndpoint(ctx, ep)
}

func (s *Service) persistDelivery(ctx context.Context, del Delivery) error {
	if s.persistence == nil {
		return nil
	}
	return s.persistence.UpsertDelivery(ctx, del)
}
