"use client";

import { ArrowLeft, Home } from "lucide-react";
import Image from "next/image";
import Link from "next/link";
import { useRouter } from "next/navigation";

import icon from "@/assets/logo/icon.svg";
import { Button } from "@/components/ui/button.tsx";

export default function NotFoundContent() {
  const router = useRouter();
  return (
    <div className="flex flex-col items-center justify-center min-h-screen">
      <div className="flex flex-col max-w-lg items-center justify-center gap-4 text-secondary-foreground">
        <Link href={"/projects"} className="flex h-10 mb-8 items-center justify-center">
          <div className="flex size-20 items-center justify-center rounded-lg bg-[#131316]">
            <Image alt="Laminar icon" src={icon} width={43} />
          </div>
        </Link>
        <div className="space-y-2">
          <h1 className="text-6xl font-bold text-center text-foreground">404</h1>
          <h2 className="text-2xl font-medium text-center">Page Not Found</h2>
        </div>

        <p className="text-center text-base max-w-md">The page you're looking for doesn't exist or has been moved.</p>
        <div className="flex flex-col sm:flex-row gap-3 mt-4">
          <Button onClick={router.back} className="px-4" size="lg" variant="outline">
            <ArrowLeft className="mr-2 size-4" />
            Back
          </Button>
          <Link href="/" passHref>
            <Button className="px-4" size="lg" variant="outlinePrimary">
              <Home className="mr-2 size-4" />
              Home
            </Button>
          </Link>
        </div>
      </div>
    </div>
  );
}
