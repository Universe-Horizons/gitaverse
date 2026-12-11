terraform {
  backend "s3" {
    bucket = "example-terraform-state"
    key    = "production/terraform.tfstate"
    region = "eu-west-1"
  }
}

provider "aws" {
  region = "eu-west-1"
}

module "app" {
  source      = "../../modules/app"
  environment = "production"
}
