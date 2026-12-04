package main

import (
	"bytes"
	"crypto/ed25519"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"time"

	authv1 "github.com/dangthobach/bpmp-platform/go/contracts/gen/bpmp/authorization/v1"
	"google.golang.org/protobuf/proto"
)

type manifest struct {
	OwnerID         string `json:"owner_id"`
	ManifestVersion string `json:"manifest_version"`
	Entries         []struct {
		ResourceType        string   `json:"resource_type"`
		Action              string   `json:"action"`
		Capability          string   `json:"capability"`
		SupportedScopeTypes []string `json:"supported_scope_types"`
		ReadableFields      []string `json:"readable_fields"`
		WritableFields      []string `json:"writable_fields"`
	} `json:"entries"`
}

func main() {
	manifestPath := flag.String("manifest", "authorization-owner-manifest.json", "manifest path")
	keyPath := flag.String("key", "../../../platform/e2e/runtime/secrets/policy-private.key", "ed25519 seed path")
	tenantID := flag.String("tenant", "00000000-0000-4000-8000-000000000001", "tenant uuid")
	role := flag.String("role", "organization-admin", "role code")
	seq := flag.Uint64("sequence", 100, "bundle sequence")
	flag.Parse()

	rawManifest, err := os.ReadFile(*manifestPath)
	if err != nil {
		panic(err)
	}
	var m manifest
	if err := json.Unmarshal(rawManifest, &m); err != nil {
		panic(err)
	}
	var rawDoc struct {
		Entries []json.RawMessage `json:"entries"`
	}
	if err := json.Unmarshal(rawManifest, &rawDoc); err != nil {
		panic(err)
	}
	rawEntries, err := json.Marshal(rawDoc.Entries)
	if err != nil {
		panic(err)
	}
	var canonicalEntries any
	if err := json.Unmarshal(rawEntries, &canonicalEntries); err != nil {
		panic(err)
	}
	var canonicalBuf bytes.Buffer
	enc := json.NewEncoder(&canonicalBuf)
	enc.SetEscapeHTML(false)
	if err := enc.Encode(canonicalEntries); err != nil {
		panic(err)
	}
	manifestDigest := sha256.Sum256(bytes.TrimSuffix(canonicalBuf.Bytes(), []byte("\n")))

	seed, err := os.ReadFile(*keyPath)
	if err != nil {
		panic(err)
	}
	priv := ed25519.NewKeyFromSeed(seed)

	now := time.Now().UTC()
	bundle := &authv1.AuthorizationPolicyBundle{
		SchemaVersion:   1,
		TenantId:        *tenantID,
		BundleSequence:  *seq,
		PolicyVersion:   "e2e-authoring-v1",
		CatalogVersion:  1,
		RevokeEpoch:     0,
		ValidFromEpochMs: uint64(now.Add(-time.Minute).UnixMilli()),
		ExpiresAtEpochMs: uint64(now.Add(30 * 24 * time.Hour).UnixMilli()),
		SigningKeyId:    "policy-key-v1",
	}

	for i, e := range m.Entries {
		bundle.ResourceCatalog = append(bundle.ResourceCatalog, &authv1.AuthorizationResourceDefinition{
			OwnerId:             m.OwnerID,
			ManifestVersion:     m.ManifestVersion,
			ManifestDigest:      manifestDigest[:],
			ResourceType:        e.ResourceType,
			Action:              e.Action,
			Capability:          e.Capability,
			SupportedScopeTypes: e.SupportedScopeTypes,
			ReadableFields:      e.ReadableFields,
			WritableFields:      e.WritableFields,
		})
		bundle.ResourceGrants = append(bundle.ResourceGrants, &authv1.AuthorizationResourceGrant{
			GrantId:        fmt.Sprintf("e2e-authoring-grant-%03d", i+1),
			OwnerId:        m.OwnerID,
			ResourceType:   e.ResourceType,
			Action:         e.Action,
			Effect:         authv1.AuthorizationPolicyEffect_AUTHORIZATION_POLICY_EFFECT_ALLOW,
			Roles:          []string{*role},
			TenantScope:    true,
			ReadableFields: e.ReadableFields,
			WritableFields: e.WritableFields,
		})
	}

	opts := proto.MarshalOptions{Deterministic: true}
	canonical, err := opts.Marshal(bundle)
	if err != nil {
		panic(err)
	}
	digest := sha256.Sum256(canonical)
	sig := ed25519.Sign(priv, digest[:])
	bundle.ContentHash = digest[:]
	bundle.Signature = sig

	signedBytes, err := opts.Marshal(bundle)
	if err != nil {
		panic(err)
	}

	fmt.Printf(
		"INSERT INTO authoring_authorization_bundle_cache (tenant_id, bundle_sequence, catalog_version, revoke_epoch, content_hash, bundle_bytes) VALUES ('%s', %d, %d, 0, decode('%s', 'hex'), decode('%s', 'hex')) ON CONFLICT (tenant_id) DO UPDATE SET bundle_sequence=EXCLUDED.bundle_sequence, catalog_version=EXCLUDED.catalog_version, revoke_epoch=EXCLUDED.revoke_epoch, content_hash=EXCLUDED.content_hash, bundle_bytes=EXCLUDED.bundle_bytes;\n",
		*tenantID, *seq, bundle.CatalogVersion, hex.EncodeToString(digest[:]), hex.EncodeToString(signedBytes),
	)
}
