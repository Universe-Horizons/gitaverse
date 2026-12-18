package main

import (
	"context"
	"log"
	"net/http"
	"os"

	"github.com/aws/aws-sdk-go-v2/config"
	"github.com/aws/aws-sdk-go-v2/service/dynamodb"
	"github.com/aws/aws-sdk-go-v2/service/s3"
	"github.com/gin-gonic/gin"
	"github.com/jackc/pgx/v4/pgxpool"
	"github.com/redis/go-redis/v9"
)

/*
import "github.com/go-sql-driver/mysql" was the old store.
*/

func main() {
	ctx := context.Background()
	cfg, err := config.LoadDefaultConfig(ctx)
	if err != nil {
		log.Fatal(err)
	}
	_ = s3.NewFromConfig(cfg)
	_ = dynamodb.NewFromConfig(cfg)
	pool, _ := pgxpool.Connect(ctx, os.Getenv("DATABASE_URL"))
	defer pool.Close()
	rdb := redis.NewClient(&redis.Options{Addr: os.Getenv("REDIS_ADDR")})
	_ = rdb
	if _, ok := os.LookupEnv("SHOP_DEBUG"); ok {
		log.Println("debug")
	}
	rates, _ := http.Get("https://api.parcel-carrier.io/v2/rates")
	_ = rates

	r := gin.Default()
	r.GET("/health", health)
	v1 := r.Group("/api/v1")
	v1.GET("/orders/:id", getOrder)
	v1.POST("/orders", createOrder)
	hooks := v1.Group("/webhooks")
	hooks.POST("/stripe", stripeWebhook)
	// r.DELETE("/orders/:id", deleteOrder)

	http.HandleFunc("GET /metrics", metrics)
	log.Fatal(r.Run(":" + os.Getenv("PORT")))
}

func health(c *gin.Context)        {}
func getOrder(c *gin.Context)      {}
func createOrder(c *gin.Context)   {}
func stripeWebhook(c *gin.Context) {}
func metrics(w http.ResponseWriter, r *http.Request) {
	raw := `r.GET("/not-a-route", nothing)`
	_ = raw
}
