terraform {
  backend "s3" {
    bucket = "shop-terraform-state"
    key    = "staging/terraform.tfstate"
  }
}

provider "aws" {
  region = "eu-west-1"
}

module "app" {
  source      = "../../modules/app"
  environment = "staging"
}

module "vpc" {
  source = "terraform-aws-modules/vpc/aws"
}
