// Command server serves the links API.
package main

import (
	"log"
	"net/http"
	"os"

	"github.com/gin-gonic/gin"

	"github.com/example/go-mini/internal/store"
)

func main() {
	db, err := store.Open(os.Getenv("DATABASE_URL"))
	if err != nil {
		log.Fatal(err)
	}
	r := gin.Default()
	r.GET("/health", func(c *gin.Context) { c.JSON(http.StatusOK, gin.H{"ok": true}) })
	r.GET("/links/:slug", func(c *gin.Context) {
		target, err := db.Lookup(c.Request.Context(), c.Param("slug"))
		if err != nil {
			c.Status(http.StatusNotFound)
			return
		}
		c.Redirect(http.StatusFound, target)
	})
	r.POST("/links", func(c *gin.Context) { c.Status(http.StatusCreated) })
	log.Fatal(r.Run(":" + os.Getenv("PORT")))
}
