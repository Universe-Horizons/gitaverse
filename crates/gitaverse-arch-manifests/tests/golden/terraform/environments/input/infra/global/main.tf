provider "google" {
  project = "shop"
  region  = "europe-west1"
}

resource "google_storage_bucket" "media" {
  name     = "shop-media"
  location = "EU"
}

resource "google_sql_database_instance" "reports" {
  database_version = "POSTGRES_16"
  settings {
    tier = "db-f1-micro"
  }
}

resource "google_cloud_run_v2_service" "web" {
  name     = "shop-web"
  location = "europe-west1"
  template {
    containers {
      image = "europe-docker.pkg.dev/shop/web:latest"
      env {
        name  = "API_TOKEN"
        value = "placeholder-value"
      }
    }
  }
}
