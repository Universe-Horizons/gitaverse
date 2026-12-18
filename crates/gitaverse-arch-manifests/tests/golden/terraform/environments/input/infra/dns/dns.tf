terraform {
  backend "gcs" {
    bucket = "shop-state"
  }
}

provider "aws" {
  region = "us-east-1"
}

resource "aws_route53_zone" "shop" {
  name = "shop.example.com"
}
