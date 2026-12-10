module github.com/acme/shop

go 1.22

require github.com/gin-gonic/gin v1.9.1

require (
	github.com/jackc/pgx/v5 v5.6.0
	github.com/spf13/cobra v1.8.0
	"github.com/stripe/stripe-go/v76" v76.25.0
	github.com/acme/shop/pkg/shared v0.0.0
	golang.org/x/sync v0.7.0 // indirect
	github.com/bytedance/sonic v1.11.6 // indirect; pulled in by gin
)

replace github.com/acme/shop/pkg/shared => ./pkg/shared
