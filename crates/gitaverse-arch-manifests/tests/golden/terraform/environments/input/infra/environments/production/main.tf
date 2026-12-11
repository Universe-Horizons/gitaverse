terraform {
  backend "s3" {
    bucket = "shop-terraform-state"
    key    = "production/terraform.tfstate"
  }
}

provider "aws" {
  region = "eu-central-1"
}

module "app" {
  source      = "../../modules/app"
  environment = "production"
}

module "vpc" {
  source = "terraform-aws-modules/vpc/aws"
}
