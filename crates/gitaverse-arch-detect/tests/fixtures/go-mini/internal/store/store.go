// Package store keeps the links in PostgreSQL.
package store

import (
	"context"

	"github.com/jackc/pgx/v5/pgxpool"
)

// Store reads and writes links.
type Store struct{ pool *pgxpool.Pool }

// Open connects to the database at url.
func Open(url string) (*Store, error) {
	pool, err := pgxpool.New(context.Background(), url)
	if err != nil {
		return nil, err
	}
	return &Store{pool: pool}, nil
}

// Lookup returns the target of slug.
func (s *Store) Lookup(ctx context.Context, slug string) (string, error) {
	var target string
	err := s.pool.QueryRow(ctx, "SELECT target FROM links WHERE slug = $1", slug).Scan(&target)
	return target, err
}
